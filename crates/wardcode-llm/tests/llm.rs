use wardcode_llm::catalog::Catalog;
use wardcode_llm::openrouter::OpenRouterClient;
use wardcode_llm::{ChatMessage, ChatRequest, LlmClient, LlmError, ModelRef, ToolDef};
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn parses_provider_model_and_variant() {
    let m = ModelRef::parse("openrouter/meta-llama/llama-3.3-70b-instruct:free#high").unwrap();
    assert_eq!(m.provider, "openrouter");
    assert_eq!(m.model, "meta-llama/llama-3.3-70b-instruct:free");
    assert_eq!(m.variant.as_deref(), Some("high"));
    assert_eq!(m.to_string(), "openrouter/meta-llama/llama-3.3-70b-instruct:free#high");
}

#[test]
fn rejects_model_without_provider() {
    assert!(ModelRef::parse("llama").is_err());
    assert!(ModelRef::parse("openrouter/").is_err());
    assert!(ModelRef::parse("/model").is_err());
}

fn sample_catalog() -> serde_json::Value {
    json!({
        "openrouter": {
            "id": "openrouter", "name": "OpenRouter", "env": ["OPENROUTER_API_KEY"],
            "models": {
                "a/free-tools:free": {"id": "a/free-tools:free", "name": "Free Tools", "tool_call": true,
                    "cost": {"input": 0, "output": 0}, "limit": {"context": 1000, "output": 100}},
                "b/free-notools:free": {"id": "b/free-notools:free", "name": "Free No Tools", "tool_call": false,
                    "cost": {"input": 0, "output": 0}},
                "c/paid": {"id": "c/paid", "name": "Paid", "tool_call": true,
                    "cost": {"input": 1.5, "output": 3}}
            }
        },
        "other": {"id": "other", "name": "Other", "models": {}}
    })
}

#[test]
fn catalog_lists_only_tool_capable_models() {
    let cat = Catalog::from_json(&sample_catalog().to_string()).unwrap();
    let ids: Vec<String> = cat.models("openrouter", false).iter().map(|m| m.id.clone()).collect();
    assert_eq!(ids, vec!["a/free-tools:free", "c/paid"]);
}

#[test]
fn catalog_free_filter_keeps_zero_cost_models() {
    let cat = Catalog::from_json(&sample_catalog().to_string()).unwrap();
    let ids: Vec<String> = cat.models("openrouter", true).iter().map(|m| m.id.clone()).collect();
    assert_eq!(ids, vec!["a/free-tools:free"]);
}

#[test]
fn catalog_finds_model_by_ref() {
    let cat = Catalog::from_json(&sample_catalog().to_string()).unwrap();
    let r = ModelRef::parse("openrouter/c/paid").unwrap();
    assert_eq!(cat.find(&r).unwrap().name, "Paid");
    assert!(cat.find(&ModelRef::parse("openrouter/zzz").unwrap()).is_none());
}

fn request() -> ChatRequest {
    ChatRequest {
        model: "a/free-tools:free".into(),
        messages: vec![ChatMessage::system("be brief"), ChatMessage::user("hi")],
        tools: vec![ToolDef {
            name: "read_file".into(),
            description: "Read a file".into(),
            parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}),
        }],
    }
}

#[tokio::test]
async fn openrouter_returns_text_tool_calls_and_cost() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("authorization", "Bearer test-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {
                "role": "assistant",
                "content": "reading",
                "tool_calls": [{"id": "call_1", "type": "function",
                    "function": {"name": "read_file", "arguments": "{\"path\":\"a.txt\"}"}}]
            }}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "cost": 0.0012}
        })))
        .mount(&server)
        .await;

    let client = OpenRouterClient::with_base_url("test-key", &server.uri());
    let resp = client.chat(request()).await.unwrap();
    assert_eq!(resp.content.as_deref(), Some("reading"));
    assert_eq!(resp.tool_calls.len(), 1);
    assert_eq!(resp.tool_calls[0].id, "call_1");
    assert_eq!(resp.tool_calls[0].name, "read_file");
    assert_eq!(resp.tool_calls[0].arguments["path"], "a.txt");
    assert!((resp.cost - 0.0012).abs() < 1e-9);
    // No total_tokens in the reply: prompt + completion.
    assert_eq!(resp.tokens, 15);

    let received = &server.received_requests().await.unwrap()[0];
    let body: serde_json::Value = serde_json::from_slice(&received.body).unwrap();
    assert_eq!(body["model"], "a/free-tools:free");
    assert_eq!(body["tools"][0]["function"]["name"], "read_file");
    assert_eq!(body["usage"]["include"], true);
}

#[tokio::test]
async fn openrouter_daily_limit_is_reported_as_daily() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(429).set_body_json(json!({
            "error": {"code": 429, "message": "Rate limit exceeded: free-models-per-day. Add 10 credits to unlock 1000 free model requests per day"}
        })))
        .mount(&server)
        .await;
    let client = OpenRouterClient::with_base_url("k", &server.uri());
    match client.chat(request()).await {
        Err(LlmError::RateLimited { daily: true, .. }) => {}
        other => panic!("expected daily rate limit, got {other:?}"),
    }
}

#[tokio::test]
async fn openrouter_minute_limit_is_not_daily() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(429).set_body_json(json!({
            "error": {"code": 429, "message": "Rate limit exceeded: free-models-per-min."}
        })))
        .mount(&server)
        .await;
    let client = OpenRouterClient::with_base_url("k", &server.uri());
    match client.chat(request()).await {
        Err(LlmError::RateLimited { daily: false, .. }) => {}
        other => panic!("expected per-minute rate limit, got {other:?}"),
    }
}

#[tokio::test]
async fn openrouter_bad_key_is_auth_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({"error": {"code": 401, "message": "No auth credentials found"}})))
        .mount(&server)
        .await;
    let client = OpenRouterClient::with_base_url("k", &server.uri());
    assert!(matches!(client.chat(request()).await, Err(LlmError::Auth(_))));
}

/// OpenRouter answers 200 and puts the error in the body. Read as a normal answer this
/// is an agent that said nothing and called nothing — a turn that looks like silence,
/// while the real reason (here: the daily limit, which has its own way out) never
/// reaches the run.
#[tokio::test]
async fn an_error_inside_a_200_is_still_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "error": {"code": 429, "message": "Rate limit exceeded: free-models-per-day"}
        })))
        .mount(&server)
        .await;
    let client = OpenRouterClient::with_base_url("k", &server.uri());
    match client.chat(request()).await {
        Err(LlmError::RateLimited { daily: true, .. }) => {}
        other => panic!("a 200 with an error object must not read as an answer: {other:?}"),
    }
}

/// A weak model writes a tool call whose arguments are not JSON, and the provider hands
/// it on as it is. Nothing may be silently dropped here: the call keeps its name and
/// carries the raw text, so the tool layer answers "missing string argument" and the
/// model can see what it wrote and write it again.
#[tokio::test]
async fn tool_arguments_that_are_not_json_arrive_as_raw_text() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"role": "assistant", "tool_calls": [
                {"id": "c1", "type": "function", "function": {"name": "read_file", "arguments": "path: a.txt"}},
                {"id": "c2", "type": "function", "function": {"name": "list_files"}}
            ]}}]
        })))
        .mount(&server)
        .await;
    let client = OpenRouterClient::with_base_url("k", &server.uri());
    let resp = client.chat(request()).await.unwrap();
    assert_eq!(resp.tool_calls.len(), 2, "neither call is thrown away: {:?}", resp.tool_calls);
    assert_eq!(resp.tool_calls[0].name, "read_file");
    assert_eq!(resp.tool_calls[0].arguments["_raw"], "path: a.txt");
    assert!(resp.tool_calls[0].arguments["path"].is_null(), "and nothing is invented");
    // No arguments at all is an empty object, not a crash and not a lost call.
    assert_eq!(resp.tool_calls[1].name, "list_files");
    assert_eq!(resp.tool_calls[1].arguments, json!({}));
}

#[tokio::test]
async fn assistant_tool_call_message_is_serialized_back() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"role": "assistant", "content": "ok"}}]
        })))
        .mount(&server)
        .await;
    let client = OpenRouterClient::with_base_url("k", &server.uri());
    let mut req = request();
    let call = wardcode_llm::ToolCall { id: "c1".into(), name: "read_file".into(), arguments: json!({"path": "x"}) };
    req.messages.push(ChatMessage::assistant(None, vec![call]));
    req.messages.push(ChatMessage::tool_result("c1", "file body"));
    client.chat(req).await.unwrap();

    let received = &server.received_requests().await.unwrap()[0];
    let body: serde_json::Value = serde_json::from_slice(&received.body).unwrap();
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs[2]["role"], "assistant");
    assert_eq!(msgs[2]["tool_calls"][0]["id"], "c1");
    assert_eq!(msgs[2]["tool_calls"][0]["function"]["arguments"], "{\"path\":\"x\"}");
    assert_eq!(msgs[3]["role"], "tool");
    assert_eq!(msgs[3]["tool_call_id"], "c1");
    assert_eq!(msgs[3]["content"], "file body");
}

// ---------- providers (D-036) ----------

use wardcode_llm::providers::{GROQ, MultiClient, OPENROUTER, detect, spec_of, split_team_model, team_model};

#[test]
fn a_pasted_key_names_its_provider() {
    assert_eq!(detect("sk-or-v1-abc").map(|p| p.id), Some("openrouter"));
    assert_eq!(detect("  gsk_abc123 ").map(|p| p.id), Some("groq"));
    assert_eq!(detect("nvapi-abc").map(|p| p.id), Some("nvidia"));
    assert_eq!(detect("hello"), None);
}

#[test]
fn model_specs_become_team_models_and_back() {
    assert_eq!(team_model("openrouter/nvidia/nemotron:free").unwrap(), "nvidia/nemotron:free");
    assert_eq!(team_model("groq/llama-3.3-70b-versatile").unwrap(), "groq:llama-3.3-70b-versatile");
    assert!(team_model("nope/x").unwrap_err().to_string().contains("known: openrouter, groq"));
    assert_eq!(split_team_model("groq:llama-3.3-70b-versatile"), (&GROQ, "llama-3.3-70b-versatile"));
    // OpenRouter ids may contain ':' and '/' too: no provider prefix means OpenRouter.
    assert_eq!(split_team_model("nvidia/nemotron-3.5:free"), (&OPENROUTER, "nvidia/nemotron-3.5:free"));
    assert_eq!(spec_of("groq:m"), "groq/m");
    assert_eq!(spec_of("openrouter/free"), "openrouter/openrouter/free");
}

fn chat_request(model: &str) -> ChatRequest {
    ChatRequest { model: model.into(), messages: vec![ChatMessage::user("hi")], tools: vec![] }
}

fn ok_body(text: &str) -> serde_json::Value {
    json!({"choices": [{"message": {"content": text}}], "usage": {"prompt_tokens": 3, "completion_tokens": 2}})
}

#[tokio::test]
async fn each_request_goes_to_its_provider_without_the_prefix() {
    let or = MockServer::start().await;
    let groq = MockServer::start().await;
    Mock::given(method("POST")).and(path("/chat/completions")).and(header("authorization", "Bearer sk-or-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ok_body("from openrouter"))).mount(&or).await;
    Mock::given(method("POST")).and(path("/chat/completions")).and(header("authorization", "Bearer gsk_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(ok_body("from groq"))).mount(&groq).await;
    let client = MultiClient::with_base_urls(&[("openrouter", "sk-or-1", &or.uri()), ("groq", "gsk_1", &groq.uri())]);
    assert_eq!(client.providers(), ["openrouter", "groq"]);
    let a = client.chat(chat_request("nvidia/x:free")).await.unwrap();
    let b = client.chat(chat_request("groq:llama-3.3-70b-versatile")).await.unwrap();
    assert_eq!((a.content.as_deref(), b.content.as_deref()), (Some("from openrouter"), Some("from groq")));
    assert_eq!(b.tokens, 5);
    // Groq gets the bare model id and none of OpenRouter's extra fields.
    let sent: serde_json::Value = serde_json::from_slice(&groq.received_requests().await.unwrap()[0].body).unwrap();
    assert_eq!(sent["model"], "llama-3.3-70b-versatile");
    assert!(sent.get("usage").is_none());
    let sent: serde_json::Value = serde_json::from_slice(&or.received_requests().await.unwrap()[0].body).unwrap();
    assert_eq!(sent["usage"]["include"], true);
}

#[tokio::test]
async fn a_model_without_a_key_says_where_to_get_one() {
    let client = MultiClient::new(&[("openrouter".into(), "sk-or-1".into())]);
    let e = client.chat(chat_request("groq:m")).await.unwrap_err();
    assert!(matches!(&e, LlmError::Auth(m) if m.contains("no Groq API key") && m.contains("console.groq.com/keys")), "{e}");
}

#[tokio::test]
async fn groq_daily_limit_is_reported_as_daily() {
    let groq = MockServer::start().await;
    let msg = "Rate limit reached for model `llama-3.3-70b-versatile` on requests per day (RPD): Limit 1000, Used 1000";
    Mock::given(method("POST")).and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(429).set_body_json(json!({"error": {"message": msg}}))).mount(&groq).await;
    let client = MultiClient::with_base_urls(&[("groq", "gsk_1", &groq.uri())]);
    let e = client.chat(chat_request("groq:llama-3.3-70b-versatile")).await.unwrap_err();
    assert!(matches!(e, LlmError::RateLimited { daily: true, .. }), "{e:?}");
}

// ---------- automatic model choice (D-037) ----------

fn groq_catalog() -> Catalog {
    Catalog::from_json(&json!({
        "groq": {"id": "groq", "name": "Groq", "models": {
            "big": {"id": "big", "name": "Big", "tool_call": true, "cost": {"input": 0.15, "output": 0.6}},
            "small": {"id": "small", "name": "Small", "tool_call": true, "cost": {"input": 0.07, "output": 0.3}},
            "old": {"id": "old", "name": "Old", "tool_call": true, "cost": {"input": 0.6, "output": 0.8}, "status": "deprecated"},
            "beta": {"id": "beta", "name": "Beta", "tool_call": true, "cost": {"input": 0.9, "output": 0.9}, "status": "beta"},
            "speech": {"id": "speech", "name": "Speech", "tool_call": false, "cost": {"input": 5, "output": 5}}
        }}
    }).to_string()).unwrap()
}

#[test]
fn stable_tool_models_are_chosen_by_price_within_a_provider() {
    let cat = groq_catalog();
    assert_eq!(cat.auto_models("groq", None), Some(("groq/big".into(), "groq/small".into())));
    // A model the provider no longer lists is skipped.
    let live = vec!["small".to_string(), "speech".to_string()];
    assert_eq!(cat.auto_models("groq", Some(&live)), Some(("groq/small".into(), "groq/small".into())));
    assert_eq!(cat.auto_models("groq", Some(&[])), None);
    assert_eq!(cat.auto_models("openrouter", None), Some(("openrouter/openrouter/free".into(), "openrouter/openrouter/free".into())));
}

#[tokio::test]
async fn the_live_model_list_is_read() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/models")).and(header("authorization", "Bearer gsk_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"object": "list", "data": [{"id": "a"}, {"id": "b"}]})))
        .mount(&server).await;
    assert_eq!(wardcode_llm::catalog::live_models(&server.uri(), "gsk_1").await.unwrap(), ["a", "b"]);
    assert!(wardcode_llm::catalog::live_models(&server.uri(), "bad").await.is_err());
}

#[tokio::test]
async fn a_broken_tool_call_refused_by_the_provider_is_worth_retrying() {
    // Seen live on Groq: 400 "Failed to parse tool call arguments as JSON".
    let groq = MockServer::start().await;
    let body = json!({"error": {"message": "Failed to parse tool call arguments as JSON", "type": "invalid_request_error", "code": "tool_use_failed"}});
    Mock::given(method("POST")).and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_json(body)).mount(&groq).await;
    let client = MultiClient::with_base_urls(&[("groq", "gsk_1", &groq.uri())]);
    let e = client.chat(chat_request("groq:m")).await.unwrap_err();
    assert!(matches!(e, LlmError::BadResponse(_)), "{e:?}");
    // Groq, live check 10: "Parsing failed. The model generated output that could not be parsed."
    let parse = MockServer::start().await;
    let body = json!({"error": {"message": "Parsing failed. The model generated output that could not be parsed. Please adjust your prompt. See 'failed_generation' for more details.", "type": "invalid_request_error"}});
    Mock::given(method("POST")).and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_json(body)).mount(&parse).await;
    let client = MultiClient::with_base_urls(&[("groq", "gsk_1", &parse.uri())]);
    assert!(matches!(client.chat(chat_request("groq:m")).await.unwrap_err(), LlmError::BadResponse(_)));
    // Other 400s stay what they are.
    let other = MockServer::start().await;
    Mock::given(method("POST")).and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "model not found"}}))).mount(&other).await;
    let client = MultiClient::with_base_urls(&[("groq", "gsk_1", &other.uri())]);
    assert!(matches!(client.chat(chat_request("groq:m")).await.unwrap_err(), LlmError::Provider { status: 400, .. }));
}

#[test]
fn free_nvidia_models_are_chosen_by_preference_not_price() {
    let cat = Catalog::from_json(&json!({
        "nvidia": {"id": "nvidia", "name": "NVIDIA", "models": {
            "nvidia/nemotron-3.5-lightning-30b-a3b": {"id": "nvidia/nemotron-3.5-lightning-30b-a3b", "name": "Lightning", "tool_call": true, "cost": {"input": 0, "output": 0}},
            "z-ai/glm-5.3-flash": {"id": "z-ai/glm-5.3-flash", "name": "GLM", "tool_call": true, "cost": {"input": 0, "output": 0}},
            "aaa/tiny": {"id": "aaa/tiny", "name": "Tiny", "tool_call": true, "cost": {"input": 0, "output": 0}}
        }}
    }).to_string()).unwrap();
    // Nemotron Super is not in this catalog: the next preferred strong model is taken.
    assert_eq!(
        cat.auto_models("nvidia", None),
        Some(("nvidia/z-ai/glm-5.3-flash".into(), "nvidia/nvidia/nemotron-3.5-lightning-30b-a3b".into()))
    );
    // None of the preferred models offered: the general rule still finds something.
    let live = vec!["aaa/tiny".to_string()];
    assert_eq!(cat.auto_models("nvidia", Some(&live)), Some(("nvidia/aaa/tiny".into(), "nvidia/aaa/tiny".into())));
}

#[test]
fn nvidia_models_keep_their_vendor_in_the_team_model_string() {
    assert_eq!(team_model("nvidia/openai/gpt-oss-20b").unwrap(), "nvidia:openai/gpt-oss-20b");
    assert_eq!(split_team_model("nvidia:openai/gpt-oss-20b").0.id, "nvidia");
    assert_eq!(split_team_model("nvidia:openai/gpt-oss-20b").1, "openai/gpt-oss-20b");
}

// ---------- a provider that stops answering ----------

#[tokio::test]
async fn a_provider_that_goes_quiet_is_given_up_on_rather_than_waited_for_forever() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        // Accepts the request, then says nothing. Without a time limit the run
        // would sit here for good, showing "thinking" the whole time.
        .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(30)))
        .mount(&server)
        .await;

    let client =
        OpenRouterClient::with_base_url("k", &server.uri()).with_request_timeout(std::time::Duration::from_millis(300));
    let started = std::time::Instant::now();
    match client.chat(request()).await {
        Err(LlmError::Timeout(_)) => {}
        other => panic!("expected a timeout, got {other:?}"),
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "it gave up quickly, not after the full delay");
}

#[tokio::test]
async fn silence_is_told_apart_from_a_provider_that_was_never_reachable() {
    // Nothing is listening on this port: the connection fails rather than stalls,
    // which is a different problem and gets a different answer upstream.
    let client = OpenRouterClient::with_base_url("k", "http://127.0.0.1:1")
        .with_request_timeout(std::time::Duration::from_secs(5));
    match client.chat(request()).await {
        Err(LlmError::Network(_)) => {}
        other => panic!("expected a network error, got {other:?}"),
    }
}

#[tokio::test]
async fn an_answer_that_arrives_in_time_is_not_cut_off() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(std::time::Duration::from_millis(200))
                .set_body_json(json!({
                    "choices": [{"message": {"role": "assistant", "content": "hello"}}],
                    "usage": {"total_tokens": 5}
                })),
        )
        .mount(&server)
        .await;

    let client =
        OpenRouterClient::with_base_url("k", &server.uri()).with_request_timeout(std::time::Duration::from_secs(5));
    let answer = client.chat(request()).await.expect("a slow but finished answer still counts");
    assert_eq!(answer.content.as_deref(), Some("hello"));
}
