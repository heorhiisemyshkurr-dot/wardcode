#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::memory::{MEMORY_LIMIT, MEMORY_NOTES, memory_prompt, recent_notes, validate_note};
use wardcode_core::{Limits, RoleModels, StopReason, Team, TeamConfig, tool_names};
use wardcode_sandbox::Role;
use wardcode_store::{Store, StoredNote};
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

fn note(id: i64, text: &str) -> StoredNote {
    StoredNote { id, kind: "decision".into(), text: text.into(), created_at: 0 }
}

#[test]
fn notes_are_checked_before_saving() {
    assert_eq!(validate_note(" Mistake ", " pytest needs __init__.py ").unwrap(), ("mistake".into(), "pytest needs __init__.py".into()));
    assert!(validate_note("idea", "x").unwrap_err().contains("architecture, decision, mistake"));
    assert!(validate_note("decision", "   ").is_err());
    assert!(validate_note("decision", &"x".repeat(501)).unwrap_err().contains("500"));
}

#[test]
fn only_the_newest_notes_that_fit_are_used_oldest_first() {
    let many: Vec<StoredNote> = (1..=60).map(|i| note(i, "short")).collect();
    let picked = recent_notes(&many);
    assert_eq!(picked.len(), MEMORY_NOTES);
    assert_eq!((picked[0].id, picked.last().unwrap().id), (21, 60), "the newest 40, oldest first");

    let big: Vec<StoredNote> = (1..=20).map(|i| note(i, &"y".repeat(450))).collect();
    let picked = recent_notes(&big);
    let bytes: usize = picked.iter().map(|n| n.text.len() + 20).sum();
    assert!(bytes <= MEMORY_LIMIT + 200 && picked.len() < 20, "the size limit applies too");
    assert_eq!(picked.last().unwrap().id, 20);
}

#[test]
fn memory_prompt_lists_notes_or_is_absent() {
    assert_eq!(memory_prompt(&[]), None);
    let p = memory_prompt(&[note(3, "division by zero raises ValueError")]).unwrap();
    assert!(p.starts_with("PROJECT MEMORY") && p.ends_with("#3 [decision] division by zero raises ValueError"));
}

#[test]
fn only_the_boss_can_remember() {
    assert!(tool_names(Role::Boss).contains(&"remember".to_string()));
    assert!(!tool_names(Role::Worker).contains(&"remember".to_string()));
    assert!(!tool_names(Role::Security).contains(&"remember".to_string()));
}

/// Two runs on one project: the Boss saves a note in the first, everyone sees it in the second.
#[tokio::test]
async fn a_note_saved_in_one_run_reaches_every_agent_in_the_next() {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let team = |llm: Arc<FakeLlm>| {
        let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
        let sandbox = Arc::new(FakeSandbox::default());
        Team::new(
            llm,
            Arc::new(FakeProvider { sandbox, languages: Default::default() }),
            Arc::new(FakeCommitter::default()),
            store.clone(),
            project.clone(),
            TeamConfig {
                models: RoleModels { boss: "m/boss".into(), worker: "m/worker".into(), security: "m/sec".into() },
                limits: Limits { rate_limit_wait_secs: 0, max_turns: 4, ..Limits::default() },
            },
            ev_tx,
        )
    };

    // Run 1: plan, then the Boss remembers; the Worker trying to remember is refused.
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))]));
    llm.push("worker", tools(&[("remember", json!({"kind": "decision", "text": "worker note"}))]));
    llm.push("boss", tools(&[("remember", json!({"kind": "architecture", "text": "calc.py holds the logic"}))]));
    llm.push("boss", tools(&[("remember", json!({"kind": "architecture", "text": "calc.py holds the logic"}))]));
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let r = team(llm.clone()).run("Make a calculator", h_rx, s_rx).await;
    assert_eq!(r.reason, StopReason::MaxTurns);
    let saved = store.notes(&project).await.unwrap();
    assert_eq!(saved.len(), 1, "the Worker cannot remember and a repeated note is not saved twice");
    assert_eq!(saved[0].text, "calc.py holds the logic");

    // Run 2 (a continued session): every agent gets the note.
    let llm = Arc::new(FakeLlm::default());
    let task = store.tasks(&project).await.unwrap()[0].id;
    // A task cannot be submitted before there is a command that checks it.
    llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest -q"}))]));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": task}))]));
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let restored = team(llm.clone()).restore().await.unwrap();
    restored.run("continue", h_rx, s_rx).await;
    let requests = llm.requests.lock().unwrap();
    for model in ["m/boss", "m/worker", "m/sec"] {
        let r = requests
            .iter()
            .find(|r| r.model == model)
            .unwrap_or_else(|| panic!("{model} had a turn"));
        assert!(r.messages[0].content.as_deref().unwrap().contains("[architecture] calc.py holds the logic"), "{model}");
    }
}
