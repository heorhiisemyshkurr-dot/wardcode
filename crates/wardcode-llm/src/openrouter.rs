//! OpenRouter adapter (OpenAI-compatible chat completions, D-015). The same adapter
//! talks to every OpenAI-compatible provider (D-036), without OpenRouter's extras.

use serde_json::{Value, json};

use crate::{
    BoxFuture, ChatMessage, ChatRequest, ChatResponse, LlmClient, LlmError, Role, ToolCall,
};

pub const OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api/v1";

/// How long one model request may take before it is given up on.
///
/// Requests are not streamed: the provider sends nothing until the whole answer is
/// ready, so this has to be a whole-request limit and it has to be generous. A
/// planning turn on a slow free model takes minutes and must not be cut off.
///
/// Without any limit a provider that accepts the request and then goes quiet hangs
/// the run for good, and on screen that looks exactly like a slow model.
pub const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// How long to wait for the connection itself. Short: this is reached before any
/// work starts, so a provider that cannot be reached should be found out quickly.
pub const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Tell a provider that went quiet apart from a connection that was never there.
///
/// They need different answers: a lost connection is nobody's fault and waiting for
/// it on the same model is right, while a provider that took the request and then
/// stopped answering should be retried a few times and then left for another model.
pub fn request_error(e: reqwest::Error) -> LlmError {
    if e.is_timeout() {
        LlmError::Timeout(e.to_string())
    } else {
        LlmError::Network(e.to_string())
    }
}

/// The HTTP client every provider adapter uses.
fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        // A builder failure here means TLS is unavailable; the plain client fails the
        // same way at the first request, with a message, instead of panicking now.
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Environment variable that can hold the key instead of the database (D-008).
pub const OPENROUTER_ENV: &str = "OPENROUTER_API_KEY";

pub struct OpenRouterClient {
    http: reqwest::Client,
    key: String,
    base_url: String,
    /// OpenRouter-only request fields (usage with cost, app title). Other providers
    /// may reject unknown fields, so they do not get them.
    openrouter: bool,
}

impl OpenRouterClient {
    pub fn new(key: &str) -> Self {
        Self::with_base_url(key, OPENROUTER_BASE_URL)
    }

    pub fn with_base_url(key: &str, base_url: &str) -> Self {
        Self {
            http: http_client(),
            key: key.to_string(),
            base_url: base_url.trim_end_matches('/').to_string(),
            openrouter: true,
        }
    }

    /// Replace the time limit on one request. For tests, and for a provider known
    /// to need longer than [`REQUEST_TIMEOUT`].
    pub fn with_request_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.http = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(CONNECT_TIMEOUT.min(timeout))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        self
    }

    /// Another OpenAI-compatible provider at `base_url` (D-036).
    pub fn compatible(key: &str, base_url: &str) -> Self {
        Self { openrouter: false, ..Self::with_base_url(key, base_url) }
    }

    async fn send(&self, request: ChatRequest) -> Result<ChatResponse, LlmError> {
        let mut body = request_body(&request);
        let mut req = self.http.post(format!("{}/chat/completions", self.base_url)).bearer_auth(&self.key);
        if self.openrouter {
            body["usage"] = json!({ "include": true });
            req = req.header("X-Title", "WardCode");
        }
        let resp = req.json(&body).send().await.map_err(request_error)?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(request_error)?;
        if !(200..300).contains(&status) {
            return Err(classify_error(status, &text));
        }
        let value: Value =
            serde_json::from_str(&text).map_err(|e| LlmError::BadResponse(e.to_string()))?;
        // OpenRouter can return 200 with an error object.
        if value.get("error").is_some() {
            let code = value["error"]["code"].as_u64().unwrap_or(500) as u16;
            return Err(classify_error(code, &text));
        }
        parse_response(&value)
    }
}

impl LlmClient for OpenRouterClient {
    fn chat(&self, request: ChatRequest) -> BoxFuture<'_, Result<ChatResponse, LlmError>> {
        Box::pin(self.send(request))
    }
}

fn role_name(r: Role) -> &'static str {
    match r {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

fn message_json(m: &ChatMessage) -> Value {
    let mut v = json!({ "role": role_name(m.role), "content": m.content });
    if !m.images.is_empty() {
        let mut parts = vec![json!({"type": "text", "text": m.content.clone().unwrap_or_default()})];
        parts.extend(m.images.iter().map(|url| json!({"type": "image_url", "image_url": {"url": url}})));
        v["content"] = Value::Array(parts);
    }
    if !m.tool_calls.is_empty() {
        v["tool_calls"] = Value::Array(
            m.tool_calls
                .iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "type": "function",
                        "function": { "name": c.name, "arguments": c.arguments.to_string() }
                    })
                })
                .collect(),
        );
    }
    if let Some(id) = &m.tool_call_id {
        v["tool_call_id"] = json!(id);
    }
    v
}

fn request_body(r: &ChatRequest) -> Value {
    let mut body = json!({
        "model": r.model,
        "messages": r.messages.iter().map(message_json).collect::<Vec<_>>(),
    });
    if !r.tools.is_empty() {
        body["tools"] = Value::Array(
            r.tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": { "name": t.name, "description": t.description, "parameters": t.parameters }
                    })
                })
                .collect(),
        );
    }
    body
}

fn parse_response(v: &Value) -> Result<ChatResponse, LlmError> {
    let msg = v["choices"]
        .get(0)
        .map(|c| &c["message"])
        .ok_or_else(|| LlmError::BadResponse("no choices in response".into()))?;
    let content = msg["content"].as_str().filter(|s| !s.is_empty()).map(String::from);
    let mut tool_calls = Vec::new();
    if let Some(calls) = msg["tool_calls"].as_array() {
        for c in calls {
            let raw = c["function"]["arguments"].as_str().unwrap_or("{}");
            // Malformed arguments from weak models become an object with the raw text,
            // so the agent gets a readable tool error instead of a crash.
            let arguments = serde_json::from_str(raw).unwrap_or_else(|_| json!({ "_raw": raw }));
            tool_calls.push(ToolCall {
                id: c["id"].as_str().unwrap_or_default().to_string(),
                name: c["function"]["name"].as_str().unwrap_or_default().to_string(),
                arguments,
            });
        }
    }
    let usage = &v["usage"];
    let cost = usage["cost"].as_f64().unwrap_or(0.0);
    let tokens = usage["total_tokens"].as_u64().unwrap_or_else(|| {
        usage["prompt_tokens"].as_u64().unwrap_or(0) + usage["completion_tokens"].as_u64().unwrap_or(0)
    });
    Ok(ChatResponse { content, tool_calls, cost, tokens })
}

fn classify_error(status: u16, body: &str) -> LlmError {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(String::from))
        .unwrap_or_else(|| body.chars().take(500).collect());
    match status {
        401 | 403 => LlmError::Auth(message),
        402 => LlmError::Payment(message),
        429 => {
            let lower = message.to_lowercase();
            // OpenRouter: "free-models-per-day"; Groq: "requests per day (RPD)", "tokens per day (TPD)".
            let daily = lower.contains("per-day") || lower.contains("per day");
            LlmError::RateLimited { daily, message }
        }
        // The model wrote a broken tool call and the provider refused it (Groq answers 400
        // "Failed to parse tool call arguments as JSON" / "tool_use_failed"). That is the
        // model's bad luck, not a bad request: the same request usually works again.
        400 if is_bad_tool_call(&message, body) => LlmError::BadResponse(message),
        _ => LlmError::Provider { status, message },
    }
}

fn is_bad_tool_call(message: &str, body: &str) -> bool {
    let m = format!("{message} {body}").to_lowercase();
    m.contains("tool_use_failed")
        || (m.contains("tool call") && (m.contains("parse") || m.contains("failed")))
        // Groq: 400 "Parsing failed. The model generated output that could not be parsed"
        // with a "failed_generation" field (live check 10).
        || m.contains("failed_generation")
        || m.contains("output that could not be parsed")
}
