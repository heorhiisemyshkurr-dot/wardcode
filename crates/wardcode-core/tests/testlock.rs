//! Locked tests of accepted work, and a test command that runs every test (D-044).
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::verify::WorkChange;
use wardcode_core::{Limits, Report, RoleModels, Team, TeamConfig};
use wardcode_llm::ChatResponse;
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

fn change(path: &str, before: Option<&str>) -> WorkChange {
    WorkChange { path: path.into(), before: before.map(String::from) }
}

/// A one-task run; `boss_before_accept` are extra Boss tool calls right before accepting.
async fn run(changes: Vec<WorkChange>, test_command: &str, boss_before_accept: Vec<ChatResponse>) -> (Report, Arc<FakeLlm>) {
    run_with_files(changes, test_command, boss_before_accept, &[]).await
}

/// [`run`] with these files in the project now (the sandbox's view after the task).
async fn run_with_files(
    changes: Vec<WorkChange>,
    test_command: &str,
    boss_before_accept: Vec<ChatResponse>,
    files: &[(&str, &str)],
) -> (Report, Arc<FakeLlm>) {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Calc", "description": "d"}]}))]));
    llm.push("boss", tools(&[]));
    llm.push("worker", tools(&[("set_test_command", json!({"command": test_command}))]));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    llm.push("security", text("Nothing found."));
    llm.push("boss", tools(&[("approve_test_command", json!({}))]));
    for r in boss_before_accept {
        llm.push("boss", r);
    }
    llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
    let sandbox = Arc::new(FakeSandbox::default());
    for (path, text) in files {
        sandbox.files.lock().unwrap().insert(path.to_string(), text.to_string());
    }
    // Real tests: they fail without the task's code.
    sandbox.fail_containing.lock().unwrap().push("WARD-CHECK-READY".into());
    let committer = Arc::new(FakeCommitter::default());
    *committer.changes.lock().unwrap() = Some(changes);
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let report = Team::new(
        llm.clone(),
        Arc::new(FakeProvider { sandbox, languages: Default::default() }),
        committer,
        store,
        project,
        TeamConfig { models: RoleModels::same("m"), limits: Limits { rate_limit_wait_secs: 0, max_turns: 8, ..Limits::default() } },
        ev_tx,
    )
    .run("calc", h_rx, s_rx)
    .await;
    (report, llm)
}

fn accepted(r: &Report) -> bool {
    r.tasks.iter().all(|t| t.status == "accepted")
}

fn models_saw(llm: &FakeLlm, text: &str) -> bool {
    llm.requests.lock().unwrap().iter().any(|r| r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains(text))))
}

#[tokio::test]
async fn changing_an_accepted_test_is_refused() {
    // tests/test_old.py was in the last commit: it guards accepted work.
    let (r, llm) = run(vec![change("calc.py", Some("old")), change("tests/test_old.py", Some("assert x == 1"))], "python -m pytest -q", vec![]).await;
    assert!(!accepted(&r), "{r:?}");
    assert!(models_saw(&llm, "changes or deletes tests of accepted work (tests/test_old.py)"));
}

#[tokio::test]
async fn new_tests_are_free_and_the_boss_can_unlock_an_old_one() {
    // A new test file is not locked.
    let (r, _) = run(vec![change("calc.py", None), change("tests/test_new.py", None)], "python -m pytest -q", vec![]).await;
    assert!(accepted(&r), "{r:?}");
    // The Boss unlocks the old test with a reason: accepted.
    let unlock = tools(&[("unlock_tests", json!({"paths": ["tests/test_old.py"], "reason": "the customer changed the rounding rule"}))]);
    let (r, llm) =
        run(vec![change("calc.py", Some("old")), change("tests/test_old.py", Some("assert x == 1"))], "python -m pytest -q", vec![unlock]).await;
    assert!(accepted(&r), "{r:?}");
    assert!(models_saw(&llm, "unlocked until the next accepted task: tests/test_old.py"));
}

#[tokio::test]
async fn a_test_command_for_one_file_is_refused() {
    let (r, llm) = run(vec![change("calc.py", None), change("tests/test_new.py", None)], "pytest tests/test_new.py", vec![]).await;
    assert!(!accepted(&r), "no test command was accepted, so nothing is");
    assert!(models_saw(&llm, "it must run the whole test suite"));
}

#[tokio::test]
async fn new_tests_may_be_added_to_a_locked_file() {
    let old = "def test_add():
    assert add(1, 2) == 3
";
    let grown = format!("{old}
def test_sub():
    assert sub(3, 1) == 2
");
    let (r, _) = run_with_files(
        vec![change("calc.py", Some("old")), change("tests/test_calc.py", Some(old))],
        "python -m pytest -q",
        vec![],
        &[("tests/test_calc.py", &grown)],
    )
    .await;
    assert!(accepted(&r), "only added: {r:?}");
    let rewritten = "def test_add():
    assert add(1, 2) == 4
";
    let (r, llm) = run_with_files(
        vec![change("calc.py", Some("old")), change("tests/test_calc.py", Some(old))],
        "python -m pytest -q",
        vec![],
        &[("tests/test_calc.py", rewritten)],
    )
    .await;
    assert!(!accepted(&r), "an old assertion changed: {r:?}");
    assert!(models_saw(&llm, "you may add new tests to the same file"));
}

#[tokio::test]
async fn a_task_cannot_be_submitted_before_there_is_a_command_that_checks_it() {
    // What a live run did: the Worker submitted with no test command, so acceptance
    // failed on "no test command is set" five times over and the run was declared
    // stuck — on a failure only the Worker could fix, in turns that were never the
    // Worker's. The refusal now reaches the Worker, holding the tool, in its own turn.
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Calc", "description": "d"}]}))]));
    llm.push("boss", tools(&[]));
    // The Worker tries to submit first and is told what is missing.
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest -q"}))]));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    llm.push("security", text("Nothing found."));
    llm.push("boss", tools(&[("approve_test_command", json!({}))]));
    llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));

    let sandbox = Arc::new(FakeSandbox::default());
    sandbox.fail_containing.lock().unwrap().push("WARD-CHECK-READY".into());
    let committer = Arc::new(FakeCommitter::default());
    *committer.changes.lock().unwrap() = Some(vec![change("calc.py", None), change("tests/test_calc.py", None)]);
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let report = Team::new(
        llm.clone(),
        Arc::new(FakeProvider { sandbox, languages: Default::default() }),
        committer,
        store,
        project,
        TeamConfig { models: RoleModels::same("m"), limits: Limits { rate_limit_wait_secs: 0, max_turns: 10, ..Limits::default() } },
        ev_tx,
    )
    .run("calc", h_rx, s_rx)
    .await;

    // The Worker was told, in its own turn, by name of the tool it holds.
    assert!(models_saw(&llm, "there is no test command yet"), "the Worker is told what is missing");
    assert!(models_saw(&llm, "set_test_command"), "and which tool sets it");
    // And once it did set one, the same task went through as usual.
    assert!(accepted(&report), "{report:?}");
}
