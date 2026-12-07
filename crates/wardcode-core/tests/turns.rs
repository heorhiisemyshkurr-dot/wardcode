//! Who speaks next (D-034): fixed rules, no model request.
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::turns::{TurnState, next_speaker};
use wardcode_core::{Limits, RoleModels, StopReason, Team, TeamConfig};
use wardcode_sandbox::Role;
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

fn s() -> TurnState {
    TurnState::default()
}

#[test]
fn the_human_is_answered_by_the_boss_first() {
    let st = TurnState { human_waiting: true, submitted_unreviewed: true, pending: true, ..s() };
    assert_eq!(next_speaker(&st), Role::Boss);
}

#[test]
fn an_agent_that_only_talked_hands_over_to_the_boss() {
    let st = TurnState { last: Some(Role::Worker), last_text_only: true, pending: true, ..s() };
    assert_eq!(next_speaker(&st), Role::Boss);
    // The Boss talking does not hand back to himself.
    let st = TurnState { last: Some(Role::Boss), last_text_only: true, pending: true, ..s() };
    assert_eq!(next_speaker(&st), Role::Worker);
}

#[test]
fn the_acceptance_flow() {
    // A task waits → Worker.
    assert_eq!(next_speaker(&TurnState { pending: true, ..s() }), Role::Worker);
    // Submitted → Security attacks it, even if other tasks wait.
    assert_eq!(next_speaker(&TurnState { submitted_unreviewed: true, pending: true, ..s() }), Role::Security);
    // Reviewed → Boss decides.
    assert_eq!(next_speaker(&TurnState { submitted_reviewed: true, pending: true, ..s() }), Role::Boss);
    // A test command waits for approval → Boss, but not twice in a row.
    assert_eq!(next_speaker(&TurnState { test_set: true, pending: true, ..s() }), Role::Boss);
    assert_eq!(next_speaker(&TurnState { test_set: true, pending: true, last: Some(Role::Boss), ..s() }), Role::Worker);
    // Nothing to do → Boss.
    assert_eq!(next_speaker(&s()), Role::Boss);
}

#[test]
fn findings_go_worker_then_security() {
    let st = TurnState { open_findings: true, last: Some(Role::Security), ..s() };
    assert_eq!(next_speaker(&st), Role::Worker, "the Worker fixes");
    let st = TurnState { open_findings: true, last: Some(Role::Worker), ..s() };
    assert_eq!(next_speaker(&st), Role::Security, "then Security checks the fix");
}

/// A whole small project: every request is an agent turn, none is spent on choosing who speaks.
#[tokio::test]
async fn no_request_is_spent_on_choosing_the_next_speaker() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Hello", "description": "d"}]}))]));
    llm.push("boss", tools(&[]));
    llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest"}))]));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    llm.push("security", text("Nothing found."));
    llm.push("boss", tools(&[("approve_test_command", json!({}))]));
    llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let sandbox = Arc::new(FakeSandbox::default());
    let report = Team::new(
        llm.clone(),
        Arc::new(FakeProvider { sandbox, languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store,
        project,
        TeamConfig { models: RoleModels::same("m"), limits: Limits { rate_limit_wait_secs: 0, max_turns: 10, ..Limits::default() } },
        ev_tx,
    )
    .run("Make hello world", h_rx, s_rx)
    .await;
    assert_eq!(report.reason, StopReason::Completed);
    let reqs = llm.requests.lock().unwrap();
    let roles: Vec<&str> = reqs
        .iter()
        .map(|r| {
            let sys = r.messages[0].content.as_deref().unwrap_or("");
            ["BOSS", "WORKER", "SECURITY"].into_iter().find(|c| sys.contains(&format!("ROLE: {c}"))).unwrap_or("other")
        })
        .collect();
    assert!(!roles.contains(&"other"), "{roles:?}");
    assert_eq!(report.requests as usize, reqs.len());
}

#[test]
fn a_boss_who_only_talks_does_not_get_the_turn_again() {
    // Seen live: a reviewed task waited, the Boss only wrote instructions, and got
    // the turn three times in a row.
    let st = TurnState { submitted_reviewed: true, pending: true, last: Some(Role::Boss), last_text_only: true, ..s() };
    assert_eq!(next_speaker(&st), Role::Worker);
    // When the Boss acted (a tool call), the rule applies as before.
    let st = TurnState { submitted_reviewed: true, pending: true, last: Some(Role::Boss), last_text_only: false, ..s() };
    assert_eq!(next_speaker(&st), Role::Boss);
}
