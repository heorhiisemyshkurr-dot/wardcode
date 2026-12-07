//! Going round in circles (D-045): the same failure again and again stops burning requests.
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::{Event, Limits, Report, RoleModels, StopReason, Team, TeamConfig};
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

fn plan() -> wardcode_llm::ChatResponse {
    tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Calc", "description": "d"}]}))])
}

async fn run(llm: Arc<FakeLlm>, sandbox: Arc<FakeSandbox>, limits: Limits) -> (Report, Vec<Event>) {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let report = Team::new(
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
    (report, events)
}

fn limits() -> Limits {
    Limits { rate_limit_wait_secs: 0, max_turns: 12, max_tool_steps: 12, ..Limits::default() }
}

#[tokio::test]
async fn the_same_acceptance_failure_warns_the_boss_then_stops_the_run() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", plan());
    llm.push("boss", tools(&[]));
    llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest -q"}))]));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    llm.push("security", text("Nothing found."));
    llm.push("boss", tools(&[("approve_test_command", json!({}))]));
    // The Boss keeps trying to accept, one try per turn, while the tests keep failing
    // the same way. (Within one turn the same call is not repeated at all.)
    for _ in 0..6 {
        llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
        llm.push("boss", text("Still failing."));
    }
    let sandbox = Arc::new(FakeSandbox::default());
    sandbox.failing_commands.lock().unwrap().insert("python -m pytest -q".into());
    let (report, events) = run(llm.clone(), sandbox, limits()).await;
    assert!(matches!(&report.reason, StopReason::Stuck { task_id: 1, reason } if reason.contains("the same failure 5 times")), "{:?}", report.reason);
    assert!(events.iter().any(|e| matches!(e, Event::Notice(n) if n.contains("failed the same way 3 times"))));
    let told = llm.requests.lock().unwrap().iter().any(|r| {
        r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("Boss: stop repeating it")))
    });
    assert!(told, "the Boss was told to change the approach");
    assert!(report.render().contains("stuck on task 1"));
}

#[tokio::test]
async fn a_command_that_fails_the_same_way_three_times_gets_a_warning() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", plan());
    for _ in 0..3 {
        llm.push("worker", tools(&[("run_command", json!({"command": "python calc.py"}))]));
    }
    let sandbox = Arc::new(FakeSandbox::default());
    sandbox.failing_commands.lock().unwrap().insert("python calc.py".into());
    let (_, _) = run(llm.clone(), sandbox, Limits { max_turns: 2, ..limits() }).await;
    let results: Vec<String> = llm
        .requests
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .messages
        .iter()
        .filter_map(|m| m.content.clone())
        .filter(|c| c.starts_with("exit code: 1"))
        .collect();
    assert_eq!(results.len(), 3);
    assert!(!results[1].contains("NOTE:") && results[2].contains("failed the same way 3 times"), "{results:?}");
}

#[tokio::test]
async fn one_task_may_not_use_more_requests_than_its_limit() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", plan());
    let (report, events) = run(llm, Arc::new(FakeSandbox::default()), Limits { max_task_requests: 3, ..limits() }).await;
    assert!(matches!(&report.reason, StopReason::Stuck { task_id: 1, reason } if reason.contains("3 model requests")), "{:?}", report.reason);
    assert!(events.iter().any(|e| matches!(e, Event::TaskSpend { id: 1, requests } if *requests > 0)), "the screen gets the task's spend");
}

/// Where exactly the limit cuts. A limit of 3 must allow the third request and stop on
/// the fourth; `>=` instead of `>` would spend the owner's time on a run that stops one
/// request early, and nothing else in the suite would notice.
#[tokio::test]
async fn the_task_limit_allows_its_last_request_and_stops_on_the_next() {
    for limit in [2u32, 3, 5] {
        let llm = Arc::new(FakeLlm::default());
        llm.push("boss", plan());
        let (report, _events) =
            run(llm, Arc::new(FakeSandbox::default()), Limits { max_task_requests: limit, ..limits() }).await;
        assert!(matches!(report.reason, StopReason::Stuck { task_id: 1, .. }), "{:?}", report.reason);
        // One request made the plan, and at that moment there was no task to charge it
        // to; then the task is charged `limit` requests and stopped by the one after.
        assert_eq!(report.requests, u64::from(limit) + 2, "limit {limit}: {:?}", report.reason);
    }
}

/// The budget is reached, not passed: a run whose cost lands exactly on the limit stops.
/// The money is the owner's, and the test pins which way the comparison points.
#[tokio::test]
async fn the_run_stops_when_the_cost_reaches_the_budget_exactly() {
    let paid = |cost: f64| wardcode_llm::ChatResponse { content: Some("thinking".into()), tool_calls: vec![], cost, tokens: 10 };

    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", paid(0.10));
    let (report, _events) = run(llm, Arc::new(FakeSandbox::default()), Limits { budget_usd: 0.10, ..limits() }).await;
    assert_eq!(report.reason, StopReason::Budget);
    assert_eq!(report.requests, 1, "it stopped on the request that reached the budget");
    assert!((report.cost - 0.10).abs() < 1e-9, "{}", report.cost);

    // A cent short of it the run goes on, and ends for some other reason.
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", paid(0.09));
    let (report, _events) = run(llm, Arc::new(FakeSandbox::default()), Limits { budget_usd: 0.10, ..limits() }).await;
    assert_ne!(report.reason, StopReason::Budget, "{:?}", report.reason);
}

#[tokio::test]
async fn the_same_call_twice_in_a_turn_is_not_run_again_unless_something_changed() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", plan());
    let read = tools(&[("read_file", json!({"path": "calc.py"}))]);
    let test = tools(&[("run_command", json!({"command": "pytest -q"}))]);
    llm.push("worker", read.clone());
    llm.push("worker", read); // nothing changed: not run again
    llm.push("worker", test.clone());
    llm.push("worker", tools(&[("write_file", json!({"path": "calc.py", "content": "x = 1\n"}))]));
    llm.push("worker", test); // a file changed since: runs again
    let sandbox = Arc::new(FakeSandbox::default());
    sandbox.files.lock().unwrap().insert("calc.py".into(), "x = 0\n".into());
    let (_, _) = run(llm.clone(), sandbox.clone(), Limits { max_turns: 2, ..limits() }).await;
    let runs = sandbox.commands.lock().unwrap().iter().filter(|(_, c)| c == "pytest -q").count();
    assert_eq!(runs, 2, "pytest ran again after the file changed");
    let told = llm.requests.lock().unwrap().iter().any(|r| {
        r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.starts_with("Not run again: you already called read_file")))
    });
    assert!(told);
}

#[tokio::test]
async fn resubmitting_an_accepted_task_says_which_task_is_next() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [
        {"title": "Engine", "description": "d"}, {"title": "Page", "description": "d"}]}))]));
    llm.push("boss", tools(&[]));
    llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest -q"}))]));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 2}))]));
    llm.push("worker", text("Submitted."));
    llm.push("security", text("Nothing found."));
    llm.push("boss", tools(&[("approve_test_command", json!({}))]));
    llm.push("boss", tools(&[("accept_task", json!({"task_id": 2}))]));
    llm.push("boss", text("Accepted."));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 2}))]));
    llm.push("worker", text("Hm."));
    let (_, _) = run(llm.clone(), Arc::new(FakeSandbox::default()), limits()).await;
    let told = llm.requests.lock().unwrap().iter().any(|r| {
        r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("already accepted. Work on task #1 (Engine) next")))
    });
    assert!(told, "{:?}", llm.requests.lock().unwrap().iter().flat_map(|r| r.messages.clone()).filter_map(|m| m.content).filter(|c| c.starts_with("ERROR") || c.starts_with("Task") || c.contains("accepted")).filter(|c| c.len() < 300).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_made_up_tool_name_gets_the_list_of_real_tools() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", plan());
    llm.push("worker", tools(&[("edit", json!({"path": "calc.py"}))]));
    llm.push("worker", text("ok"));
    let (_report, _events) = run(llm.clone(), Arc::new(FakeSandbox::default()), limits()).await;
    let told = llm.requests.lock().unwrap().iter().any(|r| {
        r.messages.iter().any(|m| {
            m.content.as_deref().is_some_and(|c| {
                c.contains("tool edit is not available to worker. Your tools: ")
                    && c.contains("write_file")
                    && c.contains("To change a file, edit_file the piece that changes; write_file makes a new file.")
            })
        })
    });
    assert!(told, "the Worker was told which tools it has");
}

/// A weak model writes a tool call whose arguments are not JSON. The provider hands the
/// raw text on under `_raw` (see the llm tests), and the dangerous reading of that is a
/// path or a content that comes out empty: a file written as "" or truncated, and the
/// model told nothing. The call has to be refused, by name, with what was missing.
#[tokio::test]
async fn a_tool_call_whose_arguments_are_not_json_is_refused_and_writes_nothing() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", plan());
    llm.push("worker", tools(&[("write_file", json!({"_raw": "{path: calc.py, content: x"}))]));
    llm.push("worker", text("ok"));
    let sandbox = Arc::new(FakeSandbox::default());
    let (_report, _events) = run(llm.clone(), sandbox.clone(), limits()).await;

    assert!(sandbox.files.lock().unwrap().is_empty(), "nothing was written: {:?}", sandbox.files.lock().unwrap());
    let said = llm
        .requests
        .lock()
        .unwrap()
        .iter()
        .flat_map(|r| r.messages.iter())
        .filter_map(|m| m.content.clone())
        .any(|c| c.contains("missing string argument"));
    assert!(said, "the Worker was told what was missing, so it can write the call again");
}
