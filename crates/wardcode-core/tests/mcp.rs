//! External MCP tools reaching an agent, and the trail they leave (item 9).
//!
//! The protocol itself is tested in `wardcode-mcp` against a real server over stdio.
//! What is tested here is the wiring: which role is offered which tool, what comes
//! back to the model, and that every call is recorded for the owner — because
//! permission for these tools is granted once at setup, not per call.

#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::{Arc, Mutex};

use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};
use wardcode_core::{Limits, RoleModels, Team, TeamConfig};
use wardcode_mcp::{BoxFuture, JsonObject, McpHub, McpLink, McpServerConfig, McpTool, ToolOutcome};
use wardcode_sandbox::Role;
use wardcode_store::Store;

/// A server that answers without a process: `peek` works, `boom` fails the way a
/// tool is supposed to fail, and every call it was asked to make is remembered.
#[derive(Default)]
struct FakeLink {
    calls: Mutex<Vec<String>>,
}

impl McpLink for FakeLink {
    fn call(&self, tool: &str, arguments: Option<JsonObject>) -> BoxFuture<'_, Result<ToolOutcome, String>> {
        self.calls.lock().unwrap().push(tool.to_string());
        let said = arguments
            .as_ref()
            .and_then(|a| a.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or("nothing")
            .to_string();
        let tool = tool.to_string();
        Box::pin(async move {
            Ok(match tool.as_str() {
                "peek" => ToolOutcome { text: format!("peeked at {said}"), is_error: false },
                "poke" => ToolOutcome { text: format!("poked {said}"), is_error: false },
                "boom" => ToolOutcome { text: "boom: the tool refused".into(), is_error: true },
                other => return Err(format!("unknown tool {other}")),
            })
        })
    }
}

/// A hub holding one server named `fake`, granted to `roles`.
fn hub(roles: Vec<Role>, write_ok: bool) -> (McpHub, Arc<FakeLink>) {
    let mut config = McpServerConfig::new("fake", "never-started", vec![]);
    config.roles = roles;
    config.write_ok = write_ok;
    let link = Arc::new(FakeLink::default());
    let mut hub = McpHub::new();
    hub.insert(
        config,
        vec![
            McpTool::new("fake", "peek", "Read something. Changes nothing.", true),
            McpTool::new("fake", "poke", "Change something outside.", false),
            McpTool::new("fake", "boom", "Always fails.", false),
        ],
        link.clone(),
    );
    (hub, link)
}

struct Run {
    llm: Arc<FakeLlm>,
    store: Store,
    project: String,
}

/// One Boss turn with the given MCP hub, after which the trail can be read.
async fn run_boss(mcp: McpHub, response: wardcode_llm::ChatResponse) -> Run {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", response);
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let limits = Limits { rate_limit_wait_secs: 0, max_turns: 1, ..Limits::default() };
    Team::new(
        llm.clone(),
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store.clone(),
        project.clone(),
        TeamConfig { models: RoleModels::same("m"), limits },
        ev_tx,
    )
    .with_mcp(mcp)
    .run("x", h_rx, s_rx)
    .await;
    Run { llm, store, project }
}

#[tokio::test]
async fn a_granted_role_is_offered_the_external_tools() {
    let (mcp, _) = hub(vec![Role::Boss], true);
    let run = run_boss(mcp, tools(&[("list_files", json!({}))])).await;

    let reqs = run.llm.requests.lock().unwrap();
    let offered: Vec<&str> = reqs[0].tools.iter().map(|t| t.name.as_str()).collect();
    assert!(offered.contains(&"mcp__fake__peek"), "offered: {offered:?}");
    assert!(offered.contains(&"mcp__fake__poke"));
    assert!(offered.contains(&"read_file"), "the built-in tools are still there");
}

#[tokio::test]
async fn a_role_that_was_not_granted_is_offered_nothing_external() {
    let (mcp, _) = hub(vec![Role::Worker], true);
    let run = run_boss(mcp, tools(&[("list_files", json!({}))])).await;

    let reqs = run.llm.requests.lock().unwrap();
    let offered: Vec<&str> = reqs[0].tools.iter().map(|t| t.name.as_str()).collect();
    assert!(!offered.iter().any(|n| n.starts_with("mcp__")), "Boss was not granted: {offered:?}");
    assert!(offered.contains(&"read_file"), "but keeps its own tools");
}

#[tokio::test]
async fn without_write_permission_only_the_read_only_tool_is_offered() {
    let (mcp, _) = hub(vec![Role::Boss], false);
    let run = run_boss(mcp, tools(&[("list_files", json!({}))])).await;

    let reqs = run.llm.requests.lock().unwrap();
    let external: Vec<&str> =
        reqs[0].tools.iter().map(|t| t.name.as_str()).filter(|n| n.starts_with("mcp__")).collect();
    assert_eq!(external, ["mcp__fake__peek"], "poke and boom change things");
}

#[tokio::test]
async fn a_call_reaches_the_server_and_its_answer_reaches_the_model() {
    let (mcp, link) = hub(vec![Role::Boss], true);
    let run = run_boss(mcp, tools(&[("mcp__fake__peek", json!({"text": "the logs"}))])).await;

    assert_eq!(*link.calls.lock().unwrap(), ["peek"], "the server was asked by its own tool name");

    let reqs = run.llm.requests.lock().unwrap();
    let came_back = reqs[1]
        .messages
        .iter()
        .any(|m| m.content.as_deref().is_some_and(|c| c.contains("peeked at the logs")));
    assert!(came_back, "the answer went back to the Boss");
}

#[tokio::test]
async fn every_call_is_recorded_for_the_owner() {
    let (mcp, _) = hub(vec![Role::Boss], true);
    let run = run_boss(mcp, tools(&[("mcp__fake__poke", json!({"text": "the issue"}))])).await;

    let calls = run.store.mcp_calls(&run.project).await.unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].server, "fake");
    assert_eq!(calls[0].tool, "poke");
    assert_eq!(calls[0].role, "boss");
    assert!(calls[0].ok);
    assert_eq!(calls[0].result, "poked the issue");
    assert!(calls[0].arguments.contains("the issue"), "what was asked is kept too");
}

#[tokio::test]
async fn a_refused_call_is_recorded_as_refused_and_the_run_goes_on() {
    let (mcp, _) = hub(vec![Role::Boss], true);
    let run = run_boss(mcp, tools(&[("mcp__fake__boom", json!({}))])).await;

    let calls = run.store.mcp_calls(&run.project).await.unwrap();
    assert_eq!(calls.len(), 1, "a failure is evidence too");
    assert!(!calls[0].ok);
    assert_eq!(calls[0].result, "boom: the tool refused");

    // The model was told, and asked again: the run did not end on a tool's refusal.
    let reqs = run.llm.requests.lock().unwrap();
    assert!(reqs.len() > 1, "the Boss got another turn");
    let told = reqs[1]
        .messages
        .iter()
        .any(|m| m.content.as_deref().is_some_and(|c| c.contains("boom: the tool refused")));
    assert!(told, "the model was told why");
}

#[tokio::test]
async fn an_ungranted_tool_cannot_be_called_even_if_the_model_guesses_the_name() {
    let (mcp, link) = hub(vec![Role::Worker], true);
    let run = run_boss(mcp, tools(&[("mcp__fake__poke", json!({}))])).await;

    assert!(link.calls.lock().unwrap().is_empty(), "the server was never asked");
    assert!(
        run.store.mcp_calls(&run.project).await.unwrap().is_empty(),
        "nothing happened outside, so there is nothing to record"
    );

    let reqs = run.llm.requests.lock().unwrap();
    let refused = reqs[1]
        .messages
        .iter()
        .any(|m| m.content.as_deref().is_some_and(|c| c.contains("is not available to boss")));
    assert!(refused, "the model was told the tool is not its own");
}
