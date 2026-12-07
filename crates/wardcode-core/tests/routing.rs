#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::routing::{Purpose, Routing, Tier, pick};
use wardcode_core::{Event, Limits, RoleModels, Team, TeamConfig};
use wardcode_llm::LlmError;
use wardcode_sandbox::Role;
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

fn models() -> RoleModels {
    RoleModels { boss: "m/boss".into(), worker: "m/worker".into(), security: "m/sec".into() }
}

fn routing(pinned: Vec<Role>) -> Routing {
    Routing { strong: "m/strong".into(), fast: "m/fast".into(), pinned }
}

const HARD: Purpose = Purpose::Turn { hard_task: true };
const EASY: Purpose = Purpose::Turn { hard_task: false };

#[test]
fn without_routing_every_agent_keeps_its_model() {
    assert_eq!(pick(None, &models(), Role::Worker, EASY), ("m/worker".into(), None));
    assert_eq!(pick(None, &models(), Role::Boss, HARD), ("m/boss".into(), None));
}

#[test]
fn routing_table() {
    let r = routing(vec![]);
    let m = models();
    assert_eq!(pick(Some(&r), &m, Role::Boss, HARD), ("m/strong".into(), Some(Tier::Strong)));
    assert_eq!(pick(Some(&r), &m, Role::Boss, EASY), ("m/strong".into(), Some(Tier::Strong)), "the Boss judges: always strong");
    assert_eq!(pick(Some(&r), &m, Role::Security, EASY), ("m/strong".into(), Some(Tier::Strong)));
    assert_eq!(pick(Some(&r), &m, Role::Worker, HARD), ("m/strong".into(), Some(Tier::Strong)));
    assert_eq!(pick(Some(&r), &m, Role::Worker, EASY), ("m/fast".into(), Some(Tier::Fast)));
}

#[test]
fn an_agent_with_its_own_model_is_not_routed() {
    let r = routing(vec![Role::Worker, Role::Boss]);
    assert_eq!(pick(Some(&r), &models(), Role::Worker, EASY), ("m/worker".into(), None));
    assert_eq!(pick(Some(&r), &models(), Role::Boss, HARD), ("m/boss".into(), None));
    assert_eq!(pick(Some(&r), &models(), Role::Security, HARD).0, "m/strong");
}

/// Runs a team with routing; returns (channel, model) of every request, the events and the store.
async fn run_routed(llm: Arc<FakeLlm>, limits: Limits) -> (Vec<(String, String)>, Vec<Event>, Store, String) {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let sandbox = Arc::new(FakeSandbox::default());
    Team::new(
        llm.clone(),
        Arc::new(FakeProvider { sandbox, languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store.clone(),
        project.clone(),
        TeamConfig { models: models(), limits },
        ev_tx,
    )
    .with_routing(Some(routing(vec![])))
    .run("Make a calculator", h_rx, s_rx)
    .await;
    let mut events = vec![];
    while let Ok(e) = ev_rx.try_recv() {
        events.push(e);
    }
    let calls = llm
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|r| {
            let sys = r.messages[0].content.clone().unwrap_or_default();
            let who = ["BOSS", "WORKER", "SECURITY"].into_iter().find(|c| sys.contains(&format!("ROLE: {c}"))).unwrap_or("?");
            (who.to_lowercase(), r.model.clone())
        })
        .collect();
    (calls, events, store, project)
}

fn limits(max_turns: u32) -> Limits {
    Limits { rate_limit_wait_secs: 0, retry_waits_secs: vec![0, 0, 0], max_turns, ..Limits::default() }
}

#[tokio::test]
async fn the_team_uses_the_fast_model_for_easy_work_and_the_strong_one_for_the_rest() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [
        {"title": "Readme", "description": "d", "difficulty": "easy"},
        {"title": "Parser", "description": "d"}]}))]));
    // The Worker submits the easy task, so Security gets a turn too.
    // A task cannot be submitted before there is a command that checks it.
    llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest -q"}))]));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    let (calls, events, store, project) = run_routed(llm, limits(3)).await;
    for (who, model) in &calls {
        let expected = match who.as_str() {
            "worker" => "m/fast", // task #1 (the first pending one) is easy
            _ => "m/strong",
        };
        assert_eq!(model, expected, "{who}");
    }
    assert!(calls.iter().any(|c| c.0 == "worker") && calls.iter().any(|c| c.0 == "security"));
    let tasks = store.tasks(&project).await.unwrap();
    assert_eq!((tasks[0].hard, tasks[1].hard), (false, true), "no difficulty given = hard");
    assert!(events.iter().any(|e| matches!(e, Event::Tool { name, detail, .. }
        if name == "model" && detail == "→ m/fast (fast: task #1 is easy)")), "{events:?}");
}

#[tokio::test]
async fn a_failing_routed_model_goes_to_the_fallback() {
    let llm = Arc::new(FakeLlm::default());
    for _ in 0..4 {
        llm.push_err("boss", LlmError::Provider { status: 503, message: "unavailable".into() });
    }
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))]));
    let mut l = limits(2);
    l.fallback_model = Some("m/fallback".into());
    let (calls, _, _, _) = run_routed(llm, l).await;
    let boss: Vec<&str> = calls.iter().filter(|c| c.0 == "boss").map(|c| c.1.as_str()).collect();
    assert_eq!(boss[..5], ["m/strong", "m/strong", "m/strong", "m/strong", "m/fallback"]);
    assert!(boss[5..].iter().all(|m| *m == "m/fallback"), "the failed model stays replaced: {boss:?}");
}
