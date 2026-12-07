#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::rules::{RULES_FILE, RULES_LIMIT, read_rules, rules_prompt};
use wardcode_core::{Event, Limits, RoleModels, StopReason, Team, TeamConfig};
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

#[test]
fn no_file_or_an_empty_file_means_no_rules() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(read_rules(dir.path()).unwrap(), None);
    std::fs::write(dir.path().join(RULES_FILE), "  \n\n").unwrap();
    assert_eq!(read_rules(dir.path()).unwrap(), None);
}

#[test]
fn rules_are_read_as_written() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(RULES_FILE), "- Python 3.12 only\n- Код и комментарии на английском\n").unwrap();
    let r = read_rules(dir.path()).unwrap().unwrap();
    assert_eq!(r.text, "- Python 3.12 only\n- Код и комментарии на английском");
    assert!(!r.truncated);
    let p = rules_prompt(&r);
    assert!(p.starts_with("PROJECT RULES") && p.contains("cannot change this file") && p.ends_with(&r.text));
}

#[test]
fn long_rules_are_cut_at_a_whole_line() {
    let dir = tempfile::tempdir().unwrap();
    // Multi-byte letters make sure the cut never splits a character.
    let line = "- правило номер раз, которое повторяется\n";
    std::fs::write(dir.path().join(RULES_FILE), line.repeat(1000)).unwrap();
    let r = read_rules(dir.path()).unwrap().unwrap();
    assert!(r.truncated);
    assert!(r.text.len() <= RULES_LIMIT);
    assert!(r.text.lines().all(|l| l == line.trim_end()), "only whole lines are kept");
}

async fn run_with_rules(rules: Option<wardcode_core::rules::Rules>) -> (Arc<FakeLlm>, Vec<Event>) {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))]));
    // A task cannot be submitted before there is a command that checks it.
    llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest -q"}))]));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    let sandbox = Arc::new(FakeSandbox::default());
    let provider = Arc::new(FakeProvider { sandbox, languages: Default::default() });
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let (_human_tx, human_rx) = mpsc::unbounded_channel();
    let (_stop_tx, stop_rx) = watch::channel(false);
    let limits = Limits { rate_limit_wait_secs: 0, max_turns: 6, ..Limits::default() };
    let team = Team::new(
        llm.clone(),
        provider,
        Arc::new(FakeCommitter::default()),
        store,
        project,
        TeamConfig {
            models: RoleModels { boss: "m/boss".into(), worker: "m/worker".into(), security: "m/sec".into() },
            limits,
        },
        ev_tx,
    )
    .with_rules(rules);
    let report = team.run("Make a calculator", human_rx, stop_rx).await;
    assert_eq!(report.reason, StopReason::MaxTurns);
    let mut events = vec![];
    while let Ok(e) = ev_rx.try_recv() {
        events.push(e);
    }
    (llm, events)
}

#[tokio::test]
async fn every_agent_gets_the_rules() {
    let rules = wardcode_core::rules::Rules { text: "- Use tabs, never spaces".into(), truncated: false };
    let (llm, events) = run_with_rules(Some(rules)).await;
    let requests = llm.requests.lock().unwrap();
    for model in ["m/boss", "m/worker", "m/sec"] {
        let agent: Vec<_> = requests
            .iter()
            .filter(|r| r.model == model)
            .collect();
        assert!(!agent.is_empty(), "{model} had a turn");
        for r in agent {
            let system = r.messages[0].content.as_deref().unwrap_or("");
            assert!(system.contains("PROJECT RULES") && system.contains("- Use tabs, never spaces"), "{model}");
        }
    }
    assert!(!events.iter().any(|e| matches!(e, Event::Notice(n) if n.contains(RULES_FILE))));
}

#[tokio::test]
async fn without_rules_nothing_is_added() {
    let (llm, _) = run_with_rules(None).await;
    assert!(llm.requests.lock().unwrap().iter().all(|r| !r.messages[0].content.as_deref().unwrap_or("").contains("PROJECT RULES")));
}

#[tokio::test]
async fn shortened_rules_are_announced() {
    let rules = wardcode_core::rules::Rules { text: "- x".into(), truncated: true };
    let (_, events) = run_with_rules(Some(rules)).await;
    assert!(events.iter().any(|e| matches!(e, Event::Notice(n) if n.contains("WARDCODE.md is longer than 8 KB"))));
}
