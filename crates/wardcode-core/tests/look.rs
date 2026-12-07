//! `look`: agents see their window or web page as a screenshot.
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};
use wardcode_core::{Event, Limits, RoleModels, Team, TeamConfig};
use wardcode_llm::LlmError;
use wardcode_sandbox::screen::Screenshot;
use wardcode_store::Store;

async fn run(llm: Arc<FakeLlm>, sandbox: Arc<FakeSandbox>) -> Vec<Event> {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let limits = Limits { rate_limit_wait_secs: 0, max_turns: 2, max_tool_steps: 3, ..Limits::default() };
    Team::new(
        llm,
        Arc::new(FakeProvider { sandbox, languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store,
        project,
        TeamConfig { models: RoleModels::same("m"), limits },
        ev_tx,
    )
    .run("calc", h_rx, s_rx)
    .await;
    let mut events = vec![];
    while let Ok(e) = ev_rx.try_recv() {
        events.push(e);
    }
    events
}

fn plan() -> wardcode_llm::ChatResponse {
    tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Window", "description": "d"}]}))])
}

fn screen() -> Arc<FakeSandbox> {
    let sandbox = Arc::new(FakeSandbox::default());
    *sandbox.screenshot.lock().unwrap() = Some(Screenshot { png: b"\x89PNG-fake".to_vec(), log: "window up".into() });
    sandbox
}

#[tokio::test]
async fn the_screenshot_reaches_the_model_as_a_picture() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", plan());
    llm.push("worker", tools(&[("look", json!({"command": "python app.py", "actions": [{"click": [10, 20]}, {"key": "Return"}]}))]));
    llm.push("worker", text("I see the window."));
    let events = run(llm.clone(), screen()).await;
    let requests = llm.requests.lock().unwrap();
    let pictures: Vec<&String> = requests.iter().flat_map(|r| r.messages.iter()).flat_map(|m| m.images.iter()).collect();
    assert!(pictures.iter().any(|p| p.starts_with("data:image/png;base64,")), "the model got the picture");
    let result = requests.iter().flat_map(|r| r.messages.iter()).find_map(|m| m.content.clone().filter(|c| c.starts_with("Screenshot taken")));
    assert!(result.is_some_and(|r| r.contains("window up")), "the app output comes with it");
    assert!(events.iter().any(|e| matches!(e, Event::Tool { name, detail, .. } if name == "looked at the app" && detail.contains("python app.py · 2 actions"))), "{events:?}");
}

#[tokio::test]
async fn a_bad_action_is_explained_to_the_agent() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", plan());
    llm.push("worker", tools(&[("look", json!({"open": "index.html", "actions": [{"click": "middle"}]}))]));
    llm.push("worker", text("ok"));
    run(llm.clone(), screen()).await;
    let told = llm.requests.lock().unwrap().iter().flat_map(|r| r.messages.clone()).any(|m| m.content.is_some_and(|c| c.contains("action 1: click needs [x, y]")));
    assert!(told, "{:?}", llm.requests.lock().unwrap().iter().flat_map(|r| r.messages.clone()).filter_map(|m| m.content).filter(|c| c.contains("ERROR")).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_model_that_cannot_see_pictures_gets_the_text_instead() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", plan());
    llm.push("worker", tools(&[("look", json!({"command": "python app.py"}))]));
    llm.push_err("worker", LlmError::Provider { status: 400, message: "image input is not supported".into() });
    llm.push("worker", text("ok"));
    run(llm.clone(), screen()).await;
    let requests = llm.requests.lock().unwrap();
    let last = requests.iter().rev().find(|r| r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("does not see images")))).expect("retried without the picture");
    assert!(last.messages.iter().all(|m| m.images.is_empty()));
}

#[test]
fn only_the_newest_screenshot_travels_with_a_request() {
    use wardcode_core::shrink_old_results;
    use wardcode_llm::ChatMessage;
    let mut m = vec![
        ChatMessage::user_with_images("first", vec!["data:image/png;base64,AAAA".into()]),
        ChatMessage::user_with_images("second", vec!["data:image/png;base64,BBBB".into()]),
    ];
    shrink_old_results(&mut m);
    assert!(m[0].images.is_empty() && m[0].content.as_deref().unwrap().contains("older screenshot"));
    assert_eq!(m[1].images.len(), 1);
}

#[tokio::test]
async fn a_page_whose_script_was_blocked_says_why() {
    // Live: a web calculator looked right and did nothing; the agents blamed their clicks.
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", plan());
    llm.push("worker", tools(&[("look", json!({"open": "index.html"}))]));
    llm.push("worker", text("ok"));
    let sandbox = Arc::new(FakeSandbox::default());
    *sandbox.screenshot.lock().unwrap() = Some(Screenshot {
        png: b"\x89PNG".to_vec(),
        log: "\"Access to script at 'file:///workspace/app.js' from origin 'null' has been blocked by CORS policy\"".into(),
    });
    run(llm.clone(), sandbox).await;
    let result = llm.requests.lock().unwrap().iter().flat_map(|r| r.messages.clone()).find_map(|m| m.content.filter(|c| c.starts_with("Screenshot taken"))).unwrap();
    assert!(result.contains("Browser console"), "{result}");
    assert!(result.contains("cannot load <script type=\"module\">"), "{result}");
}
