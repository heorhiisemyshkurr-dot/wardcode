//! Real events for the live panel (D-041): what the run starts with, who takes the
//! turn on which task, and every task status change.
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::{Event, Limits, RoleModels, StopReason, Team, TeamConfig};
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

#[tokio::test]
async fn a_small_project_reports_its_progress_step_by_step() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Hello", "description": "d", "difficulty": "easy"}]}))]));
    llm.push("boss", tools(&[]));
    llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest"}))]));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    llm.push("security", text("Nothing found."));
    llm.push("boss", tools(&[("approve_test_command", json!({}))]));
    llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let report = Team::new(
        llm,
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store.clone(),
        project.clone(),
        TeamConfig { models: RoleModels::same("m"), limits: Limits { rate_limit_wait_secs: 0, max_turns: 10, ..Limits::default() } },
        ev_tx,
    )
    .run("Make hello world", h_rx, s_rx)
    .await;
    assert_eq!(report.reason, StopReason::Completed);

    let mut events = vec![];
    while let Ok(e) = ev_rx.try_recv() {
        events.push(e);
    }
    // The run starts by saying what it loaded.
    assert!(matches!(events.iter().find(|e| matches!(e, Event::Context { .. })), Some(Event::Context { rules: false, notes: 0, skills: 0 })));
    // Task statuses, in order.
    let statuses: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            Event::TaskUpdate { id: 1, status, hard: false, title } if title == "Hello" => Some(status.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(statuses, ["pending", "submitted", "accepted"]);
    // Turns: who and, for the Worker, on which task.
    let turns: Vec<(String, Option<i64>)> = events
        .iter()
        .filter_map(|e| match e {
            Event::TurnStarted { role, task } => Some((role.clone(), *task)),
            _ => None,
        })
        .collect();
    assert_eq!(turns[0], ("boss".to_string(), None));
    assert!(turns.contains(&("worker".to_string(), Some(1))));
    assert!(turns.iter().any(|t| t.0 == "security"));
    // The task's times are saved.
    let t = &store.tasks(&project).await.unwrap()[0];
    assert!(t.started_at.is_some() && t.finished_at.is_some() && t.finished_at >= t.started_at);
}
