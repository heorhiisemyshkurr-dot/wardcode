//! Snapshots before Worker turns and the big-removal warning (D-047).
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::{Event, Limits, RoleModels, Team, TeamConfig};
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

#[tokio::test]
async fn every_worker_turn_starts_with_a_snapshot_and_big_removals_are_shown() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Calc", "description": "d"}]}))]));
    // The Worker rewrites a 30-line file down to 2 lines, then (next turn) adds a line to it.
    llm.push("worker", tools(&[("write_file", json!({"path": "calc.py", "content": "a\nb\n"}))]));
    llm.push("security", tools(&[]));
    llm.push("worker", tools(&[("write_file", json!({"path": "calc.py", "content": "a\nb\nc\n"}))]));
    let sandbox = Arc::new(FakeSandbox::default());
    let old: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    sandbox.files.lock().unwrap().insert("calc.py".into(), old);
    let committer = Arc::new(FakeCommitter::default());
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let limits = Limits { rate_limit_wait_secs: 0, max_turns: 4, max_tool_steps: 1, ..Limits::default() };
    Team::new(
        llm,
        Arc::new(FakeProvider { sandbox, languages: Default::default() }),
        committer.clone(),
        store,
        project,
        TeamConfig { models: RoleModels::same("m"), limits },
        ev_tx,
    )
    .run("calc", h_rx, s_rx)
    .await;

    let mut turns = vec![];
    let mut notices = vec![];
    while let Ok(e) = ev_rx.try_recv() {
        match e {
            Event::TurnStarted { role, .. } => turns.push(role),
            Event::Notice(n) => notices.push(n),
            _ => {}
        }
    }
    let worker_turns = turns.iter().filter(|r| *r == "worker").count();
    let snaps = committer.snapshots.lock().unwrap().clone();
    assert_eq!(snaps.len(), worker_turns, "one snapshot per Worker turn, none for the others: {turns:?} {snaps:?}");
    assert!(snaps.windows(2).all(|w| w[0] < w[1]), "names sort in time order: {snaps:?}");
    assert!(notices.iter().any(|n| n == "Worker removed most of calc.py (30 → 2 lines). /rewind can bring it back."), "{notices:?}");
    assert_eq!(notices.iter().filter(|n| n.contains("removed most")).count(), 1, "adding a line is not a removal");
}
