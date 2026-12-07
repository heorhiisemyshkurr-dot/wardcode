//! WardCode as an MCP server: what an outside client may see, and may not do.

use std::sync::Arc;

use wardcode_mcp::serve::{Asker, WardCodeServer};
use wardcode_mcp::BoxFuture;
use wardcode_store::{NewMcpCall, Store};

/// Answers without spending anything, and remembers what it was asked.
#[derive(Default)]
struct FakeAsker {
    asked: std::sync::Mutex<Vec<(String, String)>>,
}

impl Asker for FakeAsker {
    fn call(&self, model: &str, question: &str) -> BoxFuture<'_, Result<String, String>> {
        self.asked.lock().unwrap().push((model.to_string(), question.to_string()));
        let answer = format!("{model} says: 42");
        Box::pin(async move { Ok(answer) })
    }
}

async fn store_with_work() -> (Store, String) {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("calc", "/tmp/calc", "standard").await.unwrap();
    store.add_message(&project, "human", "text", "сделай калькулятор").await.unwrap();

    let task = store.insert_task(&project, "Add two numbers", "the sum of a and b").await.unwrap();
    store.update_task(task, "accepted", 2).await.unwrap();
    store.insert_finding(&project, "No input check", "a letter crashes it").await.unwrap();

    let run = store.start_run(&project).await.unwrap();
    store.finish_run(run, 12, 3400, 0.0021, "completed").await.unwrap();

    store
        .log_mcp_call(&project, &NewMcpCall {
            server: "github",
            tool: "create_issue",
            role: "worker",
            arguments: r#"{"title":"No input check"}"#,
            ok: true,
            result: "issue #7",
        })
        .await
        .unwrap();
    (store, project)
}

fn args(value: serde_json::Value) -> rmcp::model::JsonObject {
    match value {
        serde_json::Value::Object(map) => map,
        _ => panic!("the test passed something that is not an object"),
    }
}

#[tokio::test]
async fn a_read_only_server_offers_only_reading_tools() {
    let store = Store::open_in_memory().await.unwrap();
    let server = WardCodeServer::read_only(store);

    let tools = server.tools();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(names, [
        "wardcode_projects",
        "wardcode_tasks",
        "wardcode_findings",
        "wardcode_runs",
        "wardcode_external_calls",
    ]);
    assert!(
        tools.iter().all(|t| t.annotations.as_ref().and_then(|a| a.read_only_hint) == Some(true)),
        "every one says it changes nothing"
    );
    assert!(!server.policy().allow_spending);
}

#[tokio::test]
async fn spending_is_off_until_the_owner_turns_it_on() {
    let store = Store::open_in_memory().await.unwrap();
    let server = WardCodeServer::read_only(store);

    assert!(!server.tools().iter().any(|t| t.name == "wardcode_ask"), "not offered");

    // And not reachable by guessing the name either: the gate is on the answer, not
    // only on the list.
    let refused = server
        .answer("wardcode_ask", Some(&args(serde_json::json!({"model": "m", "question": "q"}))))
        .await
        .expect_err("it must refuse");
    assert!(refused.contains("--allow-spending"), "it says what is missing: {refused}");
}

#[tokio::test]
async fn with_spending_allowed_the_question_reaches_the_model() {
    let store = Store::open_in_memory().await.unwrap();
    let asker = Arc::new(FakeAsker::default());
    let server = WardCodeServer::read_only(store).with_spending(asker.clone());

    let ask = server.tools().into_iter().find(|t| t.name == "wardcode_ask").expect("offered now");
    assert_eq!(
        ask.annotations.as_ref().and_then(|a| a.read_only_hint),
        Some(false),
        "it is not pretending to be a reading tool"
    );
    assert!(ask.description.as_deref().unwrap_or("").contains("spends"), "and it says so in words");

    let answer = server
        .answer("wardcode_ask", Some(&args(serde_json::json!({"model": "openrouter/x", "question": "2+2?"}))))
        .await
        .unwrap();
    assert_eq!(answer, "openrouter/x says: 42");
    assert_eq!(*asker.asked.lock().unwrap(), [("openrouter/x".to_string(), "2+2?".to_string())]);
}

#[tokio::test]
async fn an_empty_wardcode_says_so_rather_than_failing() {
    let store = Store::open_in_memory().await.unwrap();
    let server = WardCodeServer::read_only(store);

    let answer = server.answer("wardcode_projects", None).await.unwrap();
    assert_eq!(answer, "No projects yet.");
}

#[tokio::test]
async fn the_projects_are_listed_with_what_was_asked_for() {
    let (store, project) = store_with_work().await;
    let server = WardCodeServer::read_only(store);

    let answer = server.answer("wardcode_projects", None).await.unwrap();
    assert!(answer.contains(&project), "the id is there, so the other tools can be called: {answer}");
    assert!(answer.contains("сделай калькулятор"), "and the idea, in the owner's own words: {answer}");
    assert!(answer.contains("tasks 1/1"), "{answer}");
}

#[tokio::test]
async fn the_work_of_a_project_can_be_read() {
    let (store, project) = store_with_work().await;
    let server = WardCodeServer::read_only(store);
    let p = Some(args(serde_json::json!({"project": project})));

    let tasks = server.answer("wardcode_tasks", p.as_ref()).await.unwrap();
    assert!(tasks.contains("Add two numbers") && tasks.contains("accepted"), "{tasks}");
    assert!(tasks.contains("rounds 2"), "how much rework it took: {tasks}");

    let findings = server.answer("wardcode_findings", p.as_ref()).await.unwrap();
    assert!(findings.contains("No input check") && findings.contains("a letter crashes it"), "{findings}");

    let runs = server.answer("wardcode_runs", p.as_ref()).await.unwrap();
    assert!(runs.contains("12 requests") && runs.contains("3400 tokens"), "{runs}");
    assert!(runs.contains("0.0021") && runs.contains("completed"), "what it cost and why it stopped: {runs}");

    let calls = server.answer("wardcode_external_calls", p.as_ref()).await.unwrap();
    assert!(calls.contains("github__create_issue") && calls.contains("worker"), "{calls}");
    assert!(calls.contains("issue #7"), "{calls}");
}

#[tokio::test]
async fn a_project_with_nothing_in_it_answers_in_words_not_in_emptiness() {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("new", "/tmp/new", "standard").await.unwrap();
    let server = WardCodeServer::read_only(store);
    let p = Some(args(serde_json::json!({"project": project})));

    for (tool, expected) in [
        ("wardcode_tasks", "no tasks yet"),
        ("wardcode_findings", "Security reported nothing"),
        ("wardcode_runs", "has not been run yet"),
        ("wardcode_external_calls", "No external tool was called"),
    ] {
        let answer = server.answer(tool, p.as_ref()).await.unwrap();
        assert!(answer.contains(expected), "{tool}: {answer}");
    }
}

#[tokio::test]
async fn a_tool_called_without_a_project_says_where_to_get_one() {
    let store = Store::open_in_memory().await.unwrap();
    let server = WardCodeServer::read_only(store);

    for tool in ["wardcode_tasks", "wardcode_findings", "wardcode_runs", "wardcode_external_calls"] {
        let refused = server.answer(tool, None).await.expect_err("a project is needed");
        assert!(refused.contains("wardcode_projects"), "{tool}: {refused}");
    }
}

#[tokio::test]
async fn an_unknown_tool_is_named_in_the_refusal() {
    let store = Store::open_in_memory().await.unwrap();
    let server = WardCodeServer::read_only(store);

    let refused = server.answer("wardcode_delete_everything", None).await.expect_err("there is no such tool");
    assert!(refused.contains("wardcode_delete_everything"), "{refused}");
}

#[tokio::test]
async fn the_only_way_to_a_tool_that_does_something_is_the_owner_allowing_it() {
    let store = Store::open_in_memory().await.unwrap();

    // The whole point of the read-only default: an outside program, whose requests
    // the owner does not see as they happen, gets nothing that acts on the world.
    let shut = WardCodeServer::read_only(store.clone());
    assert!(
        shut.tools().iter().all(|t| t.annotations.as_ref().and_then(|a| a.read_only_hint) == Some(true)),
        "a read-only server offers nothing that acts"
    );

    let open = WardCodeServer::read_only(store).with_spending(Arc::new(FakeAsker::default()));
    let acting: Vec<String> = open
        .tools()
        .iter()
        .filter(|t| t.annotations.as_ref().and_then(|a| a.read_only_hint) != Some(true))
        .map(|t| t.name.to_string())
        .collect();
    assert_eq!(acting, ["wardcode_ask"], "and allowing it adds exactly one, the one that was asked for");
}
