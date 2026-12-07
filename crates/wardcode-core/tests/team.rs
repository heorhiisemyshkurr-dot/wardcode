mod support;

use std::sync::Arc;

use wardcode_core::{Event, Limits, Report, RoleModels, RunKind, Status, StopReason, Team, TeamConfig};
use wardcode_llm::LlmError;
use wardcode_sandbox::Role;
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

struct Harness {
    llm: Arc<FakeLlm>,
    sandbox: Arc<FakeSandbox>,
    provider: Arc<FakeProvider>,
    committer: Arc<FakeCommitter>,
    store: Store,
    limits: Limits,
}

impl Harness {
    async fn new() -> Self {
        let sandbox = Arc::new(FakeSandbox::default());
        Self {
            llm: Arc::new(FakeLlm::default()),
            provider: Arc::new(FakeProvider { sandbox: sandbox.clone(), languages: Default::default() }),
            sandbox,
            committer: Arc::new(FakeCommitter::default()),
            store: Store::open_in_memory().await.unwrap(),
            limits: Limits { rate_limit_wait_secs: 0, retry_waits_secs: vec![0, 0, 0], network_waits_secs: vec![0; 12], ..Limits::default() },
        }
    }

    async fn run_with(self, human: Vec<&str>) -> (Report, Vec<Event>, Self) {
        let project = self.store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let (human_tx, human_rx) = mpsc::unbounded_channel();
        for h in human {
            human_tx.send(h.to_string()).unwrap();
        }
        let (_stop_tx, stop_rx) = watch::channel(false);
        let team = Team::new(
            self.llm.clone(),
            self.provider.clone(),
            self.committer.clone(),
            self.store.clone(),
            project,
            TeamConfig {
                models: RoleModels { boss: "m/boss".into(), worker: "m/worker".into(), security: "m/sec".into() },
                limits: self.limits.clone(),
            },
            ev_tx,
        );
        let report = team.run("Сделай hello world на Node", human_rx, stop_rx).await;
        let mut events = vec![];
        while let Ok(e) = ev_rx.try_recv() {
            events.push(e);
        }
        (report, events, self)
    }

    /// Run, and press stop after `ms` milliseconds; also how long the run took.
    async fn run_stopped_after(self, ms: u64) -> (Report, std::time::Duration, Self) {
        let project = self.store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
        let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
        let (_human_tx, human_rx) = mpsc::unbounded_channel();
        let (stop_tx, stop_rx) = watch::channel(false);
        let team = Team::new(
            self.llm.clone(),
            self.provider.clone(),
            self.committer.clone(),
            self.store.clone(),
            project,
            TeamConfig {
                models: RoleModels { boss: "m/boss".into(), worker: "m/worker".into(), security: "m/sec".into() },
                limits: self.limits.clone(),
            },
            ev_tx,
        );
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
            let _ = stop_tx.send(true);
            // Keep the sender alive until the run has seen it.
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        });
        let started = std::time::Instant::now();
        let report = team.run("Сделай hello world на Node", human_rx, stop_rx).await;
        (report, started.elapsed(), self)
    }

    async fn run(self) -> (Report, Vec<Event>, Self) {
        self.run_with(vec![]).await
    }
}

/// Boss plans one task, Worker builds and submits it, Boss approves the test command.
fn script_until_submitted(llm: &FakeLlm) {
    llm.push("boss", tools(&[("create_tasks", json!({"language": "node", "tasks": [{"title": "Hello", "description": "print hello"}]}))]));
    llm.push("boss", text("План готов. Работай, лентяй."));
    llm.push("worker", tools(&[
        ("write_file", json!({"path": "index.js", "content": "console.log('hello')"})),
        ("set_test_command", json!({"command": "node index.js"})),
    ]));
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1, "summary": "prints hello"}))]));
    llm.push("worker", text("Сдал."));
    llm.push("boss", tools(&[("approve_test_command", json!({}))]));
    llm.push("boss", text("Безопасник, ломай."));
    llm.push("security", tools(&[("run_command", json!({"command": "cat index.js"}))]));
    llm.push("security", text("Пока чисто."));
}

#[tokio::test]
async fn team_completes_a_small_project() {
    let h = Harness::new().await;
    script_until_submitted(&h.llm);
    h.llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
    h.llm.push("boss", text("Сойдёт."));

    let (report, _events, h) = h.run().await;
    assert_eq!(report.reason, StopReason::Completed);
    assert_eq!(h.provider.languages.lock().unwrap().as_slice(), ["node"]);
    assert_eq!(h.sandbox.files.lock().unwrap().get("index.js").unwrap(), "console.log('hello')");
    assert_eq!(h.committer.commits.lock().unwrap().as_slice(), ["Task 1: Hello"]);
    // Tests were run by the core in the worker container before accepting.
    assert!(h.sandbox.commands.lock().unwrap().contains(&(Role::Worker, "node index.js".to_string())));
    let tasks = h.store.tasks(&report.project).await.unwrap();
    assert_eq!(tasks[0].status, "accepted");
}

/// D-089. Five finished runs had left 17 containers running: nothing ever stopped
/// them, because `remove` is a command of the user's (P-13) and the end of a run called
/// nothing at all.
#[tokio::test]
async fn a_finished_run_stops_the_containers_it_started() {
    let h = Harness::new().await;
    script_until_submitted(&h.llm);
    h.llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
    h.llm.push("boss", text("Сойдёт."));

    let (report, _events, h) = h.run().await;
    assert_eq!(report.reason, StopReason::Completed);
    assert_eq!(*h.sandbox.stops.lock().unwrap(), 1, "once, at the end");
}

/// Every way out of a run is the end of a run: a limit or a Stop leaves no container
/// behind either.
#[tokio::test]
async fn a_run_cut_short_stops_them_too() {
    let mut h = Harness::new().await;
    h.limits.max_rounds = 1;
    h.llm.push("boss", tools(&[("create_tasks", json!({"language": "node", "tasks": [{"title": "Hello", "description": "x"}]}))]));
    h.llm.push("boss", text("Работай."));
    let (report, _events, h) = h.run().await;
    assert_ne!(report.reason, StopReason::Completed, "{:?}", report.reason);
    assert_eq!(*h.sandbox.stops.lock().unwrap(), 1, "{:?}", report.reason);
}

/// A run that never got as far as a plan has no containers, and stopping nothing must
/// not become an error on the way out.
#[tokio::test]
async fn a_run_without_a_plan_has_nothing_to_stop() {
    let mut h = Harness::new().await;
    h.limits.max_turns = 2;
    h.llm.push("boss", text("Сначала поговорим."));
    h.llm.push("boss", text("И ещё поговорим."));
    let (_report, _events, h) = h.run().await;
    assert_eq!(*h.sandbox.stops.lock().unwrap(), 0);
}

#[tokio::test]
async fn accept_is_refused_while_a_finding_is_open() {
    let h = Harness::new().await;
    h.llm.push("boss", tools(&[("create_tasks", json!({"language": "node", "tasks": [{"title": "Hello", "description": "x"}]}))]));
    h.llm.push("boss", text("Работай."));
    h.llm.push("worker", tools(&[("set_test_command", json!({"command": "node index.js"})), ("submit_task", json!({"task_id": 1, "summary": "s"}))]));
    h.llm.push("worker", text("Сдал."));
    h.llm.push("boss", tools(&[("approve_test_command", json!({}))]));
    h.llm.push("boss", text("ok"));
    h.llm.push("security", tools(&[("report_finding", json!({"title": "Secret in code", "details": "hardcoded token"}))]));
    h.llm.push("security", text("Нашёл дыру."));
    h.llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
    h.llm.push("boss", text("…"));
    // Stop afterwards via the turn limit.
    let mut h = h;
    h.limits.max_turns = 5;

    let (report, _events, h) = h.run().await;
    assert_eq!(report.reason, StopReason::MaxTurns);
    assert!(h.committer.commits.lock().unwrap().is_empty());
    let requests = h.llm.requests.lock().unwrap();
    let refused = requests.iter().any(|r| {
        r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("open finding")))
    });
    assert!(refused, "the Boss must be told why accept was refused");
    assert_eq!(report.open_findings.len(), 1);
}

#[tokio::test]
async fn reject_with_all_conditions_met_auto_accepts() {
    let h = Harness::new().await;
    script_until_submitted(&h.llm);
    h.llm.push("boss", tools(&[("reject_task", json!({"task_id": 1, "reason": "не идеально"}))]));
    h.llm.push("boss", text("Тьфу."));

    let (report, events, h) = h.run().await;
    assert_eq!(report.reason, StopReason::Completed);
    assert_eq!(h.committer.commits.lock().unwrap().len(), 1);
    assert!(events.iter().any(|e| matches!(e, Event::Note(n) if n.contains("accepted automatically"))), "a quiet note, not a warning");
}

#[tokio::test]
async fn rounds_limit_stops_the_team() {
    let mut h = Harness::new().await;
    h.limits.max_rounds = 1;
    script_until_submitted(&h.llm);
    h.sandbox.failing_commands.lock().unwrap().insert("node index.js".into());
    h.llm.push("boss", tools(&[("reject_task", json!({"task_id": 1, "reason": "тесты падают"}))]));

    let (report, _events, _h) = h.run().await;
    assert_eq!(report.reason, StopReason::RoundsLimit { task_id: 1 });
}

#[tokio::test]
async fn daily_rate_limit_stops_with_top_up_advice() {
    let h = Harness::new().await;
    h.llm.push_err("boss", LlmError::RateLimited { daily: true, message: "free-models-per-day".into() });
    let (report, _events, _h) = h.run().await;
    // The run's models are OpenRouter ones (no provider prefix).
    assert_eq!(report.reason, StopReason::DailyLimit { provider: "openrouter".into() });
    assert!(report.render().contains("$10"));
}

#[tokio::test]
async fn budget_limit_stops_the_team() {
    let mut h = Harness::new().await;
    h.limits.budget_usd = 0.01;
    let mut r = text("План позже.");
    r.cost = 0.02;
    h.llm.push("boss", r);
    let (report, _events, _h) = h.run().await;
    assert_eq!(report.reason, StopReason::Budget);
    assert!(report.cost >= 0.02);
}

#[tokio::test]
async fn security_cannot_write_project_code() {
    let mut h = Harness::new().await;
    h.limits.max_turns = 3;
    h.llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))]));
    h.llm.push("boss", text("ok"));
    // The Worker submits; then it is Security's turn.
    // A task cannot be submitted before there is a command that checks it.
    h.llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest -q"}))]));
    h.llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    h.llm.push("security", tools(&[("write_file", json!({"path": "app.py", "content": "pwned"}))]));
    h.llm.push("security", text("попробовал"));

    let (_report, _events, h) = h.run().await;
    assert!(h.sandbox.files.lock().unwrap().get("app.py").is_none());
    let requests = h.llm.requests.lock().unwrap();
    assert!(requests.iter().any(|r| r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("may not write")))));
}

#[tokio::test]
async fn human_messages_reach_the_agents() {
    let mut h = Harness::new().await;
    h.limits.max_turns = 1;
    let (_report, _events, h) = h.run_with(vec!["Добавьте README"]).await;
    let requests = h.llm.requests.lock().unwrap();
    assert!(requests.iter().any(|r| r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("[human]: Добавьте README")))));
}

#[tokio::test]
async fn idle_talk_triggers_a_warning() {
    let mut h = Harness::new().await;
    h.limits.max_turns = 5;
    h.llm.push("boss", tools(&[("create_tasks", json!({"language": "node", "tasks": [{"title": "T", "description": "d"}]}))]));
    h.llm.push("boss", text("ok"));
    let (_report, events, h) = h.run().await;
    // The human sees a quiet note; the Boss gets the rule in its history.
    assert!(events.iter().any(|e| matches!(e, Event::Note(n) if n == "nudged the Boss: 3 turns without any action")), "{events:?}");
    assert!(!events.iter().any(|e| matches!(e, Event::Notice(n) if n.contains("P-05"))));
    let told = h.llm.requests.lock().unwrap().iter().any(|r| {
        r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("P-05: 3 turns in a row")))
    });
    assert!(told, "the Boss still gets the rule");
}

#[tokio::test]
async fn boss_without_plan_is_reminded_then_stopped() {
    let h = Harness::new().await;
    // Empty answers (no text, no tools): reminded, then stopped after 3 tries.
    for _ in 0..3 {
        h.llm.push("boss", wardcode_llm::ChatResponse { content: None, tool_calls: vec![], cost: 0.0, tokens: 10 });
    }
    let (report, _events, h) = h.run().await;
    assert!(matches!(report.reason, StopReason::Error(_)));
    let boss_calls = h.llm.requests.lock().unwrap().iter().filter(|r| r.model == "m/boss").count();
    assert_eq!(boss_calls, 3);
}

#[tokio::test]
async fn status_is_sent_after_each_turn() {
    let h = Harness::new().await;
    script_until_submitted(&h.llm);
    h.llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
    h.llm.push("boss", text("Fine."));
    let (_report, events, _h) = h.run().await;
    let statuses: Vec<&Status> =
        events.iter().filter_map(|e| if let Event::Status(s) = e { Some(s) } else { None }).collect();
    assert!(!statuses.is_empty());
    assert_eq!(statuses[0].turn, 1);
    assert_eq!(statuses[0].max_turns, 200);
    assert_eq!(statuses[0].max_rounds, 10);
    assert_eq!(statuses[0].budget, 5.0);
    assert!(statuses.windows(2).all(|w| w[1].turn == w[0].turn + 1));
}

#[test]
fn report_is_in_english() {
    let r = Report {
        project: "demo".into(),
        reason: StopReason::Completed,
        tasks: vec![wardcode_core::TaskSummary { id: 1, title: "Hello".into(), status: "accepted".into(), rounds: 0 }],
        open_findings: vec![(3, "XSS".into())],
        requests: 4,
        tokens: 1200,
        cost: 0.5,
        time: Default::default(),
    };
    let s = r.render();
    assert!(s.starts_with("WardCode report"));
    assert!(s.contains("All tasks accepted"));
    assert!(s.contains("Tasks:"));
    assert!(s.contains("Open Security findings:"));
    assert!(s.contains("Model requests: 4, tokens: 1200, cost: $0.5000"));
}

#[tokio::test]
async fn tokens_are_counted_per_run() {
    let h = Harness::new().await;
    script_until_submitted(&h.llm);
    h.llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
    h.llm.push("boss", text("ok"));
    let (report, _events, h) = h.run().await;
    // Every fake reply reports 10 tokens.
    assert_eq!(report.tokens, report.requests * 10);
    let runs = h.store.runs(&report.project).await.unwrap();
    assert_eq!(runs[0].tokens as u64, report.tokens);
}

async fn run_kind(h: Harness, kind: RunKind) -> (Report, Harness) {
    let project = h.store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_human_tx, human_rx) = mpsc::unbounded_channel();
    let (_stop_tx, stop_rx) = watch::channel(false);
    let team = Team::new(
        h.llm.clone(),
        h.provider.clone(),
        h.committer.clone(),
        h.store.clone(),
        project,
        TeamConfig {
            models: RoleModels { boss: "m/boss".into(), worker: "m/worker".into(), security: "m/sec".into() },
            limits: h.limits.clone(),
        },
        ev_tx,
    )
    .with_kind(kind);
    let report = team.run("Сделай hello world", human_rx, stop_rx).await;
    (report, h)
}

#[tokio::test]
async fn plan_only_stops_after_the_plan() {
    let h = Harness::new().await;
    h.llm.push("boss", tools(&[("create_tasks", json!({"language": "node", "tasks": [{"title": "Hello", "description": "x"}]}))]));
    h.llm.push("boss", text("План готов."));
    let (report, h) = run_kind(h, RunKind::PlanOnly).await;
    assert_eq!(report.reason, StopReason::Planned);
    assert_eq!(report.tasks.len(), 1);
    assert_eq!(report.tasks[0].status, "pending");
    // Only the Boss worked: no moderator call, no Worker turn.
    let requests = h.llm.requests.lock().unwrap();
    assert!(requests.iter().all(|r| r.model == "m/boss"));
    assert!(report.render().contains("press Enter to start"));
}

#[tokio::test]
async fn review_runs_security_then_boss_and_open_findings_keep_the_team_working() {
    let mut h = Harness::new().await;
    h.limits.max_turns = 4;
    // A finished project: one accepted task.
    let project = h.store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let t = h.store.insert_task(&project, "Hello", "x").await.unwrap();
    h.store.update_task(t, "accepted", 0).await.unwrap();
    h.store.set_project_language(&project, "node").await.unwrap();
    h.llm.push("security", tools(&[("report_finding", json!({"title": "No input check", "details": "crash on empty"}))]));
    h.llm.push("security", text("Нашёл."));
    h.llm.push("boss", text("Исправить."));
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_human_tx, human_rx) = mpsc::unbounded_channel();
    let (_stop_tx, stop_rx) = watch::channel(false);
    let team = Team::new(
        h.llm.clone(),
        h.provider.clone(),
        h.committer.clone(),
        h.store.clone(),
        project,
        TeamConfig {
            models: RoleModels { boss: "m/boss".into(), worker: "m/worker".into(), security: "m/sec".into() },
            limits: h.limits.clone(),
        },
        ev_tx,
    )
    .with_kind(RunKind::Review)
    .restore()
    .await
    .unwrap();
    let report = team.run("", human_rx, stop_rx).await;

    let requests = h.llm.requests.lock().unwrap();
    let roles: Vec<&str> = requests.iter().map(|r| r.model.as_str()).collect();
    assert_eq!(&roles[..2], ["m/sec", "m/sec"], "Security goes first");
    assert!(requests[0].messages[1].content.as_deref().unwrap().contains("full review"));
    // All tasks were accepted, but the open finding keeps the team going until a limit.
    assert_eq!(report.reason, StopReason::MaxTurns);
    assert_eq!(report.open_findings.len(), 1);
}

#[tokio::test]
async fn a_stopped_session_is_resumed_from_the_store() {
    let mut h = Harness::new().await;
    h.limits.max_turns = 4;
    script_until_submitted(&h.llm);
    let (first, _events, h) = h.run().await;
    assert_eq!(first.reason, StopReason::MaxTurns);

    // A new process: fresh model, same database and project.
    let llm = Arc::new(FakeLlm::default());
    llm.push("security", text("Still clean."));
    llm.push("boss", tools(&[("accept_task", json!({"task_id": 1}))]));
    llm.push("boss", text("Fine."));
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_human_tx, human_rx) = mpsc::unbounded_channel();
    let (_stop_tx, stop_rx) = watch::channel(false);
    let team = Team::new(
        llm.clone(),
        h.provider.clone(),
        h.committer.clone(),
        h.store.clone(),
        first.project.clone(),
        TeamConfig {
            models: RoleModels { boss: "m/boss".into(), worker: "m/worker".into(), security: "m/sec".into() },
            limits: Limits { rate_limit_wait_secs: 0, retry_waits_secs: vec![0, 0, 0], network_waits_secs: vec![0; 12], ..Limits::default() },
        },
        ev_tx,
    )
    .restore()
    .await
    .unwrap();
    let report = team.run("", human_rx, stop_rx).await;

    assert_eq!(report.reason, StopReason::Completed);
    assert_eq!(report.tasks.len(), 1);
    // Containers restarted from the saved language, the plan was not made again.
    assert_eq!(h.provider.languages.lock().unwrap().as_slice(), ["node", "node"]);
    let requests = llm.requests.lock().unwrap();
    assert!(!requests.iter().any(|r| r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("create the plan now")))));
    // Agents still see the earlier chat.
    assert!(requests.iter().any(|r| r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("prints hello")))));
    assert_eq!(h.committer.commits.lock().unwrap().as_slice(), ["Task 1: Hello"]);
}

#[tokio::test]
async fn a_question_instead_of_a_plan_waits_for_the_human() {
    let h = Harness::new().await;
    h.llm.push("boss", text("What would you like to build?"));
    let (report, _events, h) = h.run_with(vec![]).await;
    assert_eq!(report.reason, StopReason::Question);
    assert_eq!(report.reason.id(), "question");
    assert!(report.render().contains("Type your answer"));
    // One request only: the Boss is not pushed again and again.
    assert_eq!(h.llm.requests.lock().unwrap().len(), 1);
}

// ---------- error recovery ----------

fn plan() -> wardcode_llm::ChatResponse {
    tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))])
}

fn unavailable() -> LlmError {
    LlmError::Provider { status: 503, message: "provider overloaded".into() }
}

async fn notices(h: &Harness, report: &Report) -> Vec<String> {
    h.store
        .messages(&report.project)
        .await
        .unwrap()
        .into_iter()
        .filter(|m| m.kind == "notice")
        .map(|m| m.content)
        .collect()
}

fn boss_models(h: &Harness) -> Vec<String> {
    h.llm
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.messages[0].content.as_deref().unwrap_or("").contains("ROLE: BOSS"))
        .map(|r| r.model.clone())
        .collect()
}

#[tokio::test]
async fn temporary_errors_are_retried() {
    let h = Harness::new().await;
    h.llm.push_err("boss", unavailable());
    h.llm.push_err("boss", LlmError::Network("connection reset".into()));
    h.llm.push("boss", plan());
    let (report, h) = run_kind(h, RunKind::PlanOnly).await;
    assert_eq!(report.reason, StopReason::Planned);
    let models = boss_models(&h);
    assert!(models.len() >= 3 && models.iter().all(|m| m == "m/boss"), "the same model is tried again: {models:?}");
    // The pauses are a passing state on the screen, not chat lines: they do not fill the
    // history the agents get with every request.
    let n = notices(&h, &report).await;
    assert!(!n.iter().any(|t| t.contains("Retry")), "{n:?}");
    let history_mentions_retry = h.llm.requests.lock().unwrap().iter().any(|r| {
        r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("Retry 1/3")))
    });
    assert!(!history_mentions_retry);
}

#[tokio::test]
async fn errors_a_retry_cannot_fix_stop_at_once() {
    let h = Harness::new().await;
    h.llm.push_err("boss", LlmError::Auth("invalid key".into()));
    let (report, h) = run_kind(h, RunKind::PlanOnly).await;
    assert!(matches!(&report.reason, StopReason::Error(e) if e.contains("invalid key")));
    assert_eq!(boss_models(&h).len(), 1, "no retry for a bad key");
    assert!(!notices(&h, &report).await.iter().any(|t| t.contains("Retry")));
}

#[tokio::test]
async fn a_model_that_keeps_failing_is_replaced_by_the_fallback() {
    let mut h = Harness::new().await;
    h.limits.fallback_model = Some("m/fallback".into());
    for _ in 0..4 {
        h.llm.push_err("boss", unavailable());
    }
    h.llm.push("boss", plan());
    let (report, h) = run_kind(h, RunKind::PlanOnly).await;
    assert_eq!(report.reason, StopReason::Planned);
    let models = boss_models(&h);
    assert_eq!(models[..4], ["m/boss"; 4], "first try and three retries");
    assert_eq!(models[4], "m/fallback");
    let n = notices(&h, &report).await;
    assert!(n.iter().any(|t| t.contains("m/boss keeps failing, switching to m/fallback")), "{n:?}");
}

#[tokio::test]
async fn without_a_fallback_a_failing_model_stops_the_run() {
    for fallback in [None, Some("m/boss".to_string())] {
        let mut h = Harness::new().await;
        h.limits.fallback_model = fallback.clone();
        for _ in 0..4 {
            h.llm.push_err("boss", unavailable());
        }
        let (report, h) = run_kind(h, RunKind::PlanOnly).await;
        assert!(
            matches!(&report.reason, StopReason::Error(e) if e.contains("keeps failing")),
            "{fallback:?}: {:?}",
            report.reason
        );
        assert_eq!(boss_models(&h).len(), 4, "{fallback:?}: no switch to the same model");
    }
}

fn per_minute(message: &str) -> LlmError {
    LlmError::RateLimited { daily: false, message: message.into() }
}

#[tokio::test]
async fn per_minute_limits_are_waited_out_instead_of_ending_the_run() {
    // Live check 7: free Groq hits its 8000 tokens-a-minute limit every few requests;
    // the fourth one in a row used to end the whole run.
    let h = Harness::new().await;
    for _ in 0..6 {
        h.llm.push_err("boss", per_minute("Limit 8000, Used 5710, Requested 2327. Please try again in 277.5ms."));
    }
    h.llm.push("boss", plan());
    let (report, h) = run_kind(h, RunKind::PlanOnly).await;
    assert_eq!(report.reason, StopReason::Planned);
    let models = boss_models(&h);
    assert!(models.len() >= 7 && models.iter().all(|m| m == "m/boss"), "the same model, waited out: {models:?}");
}

#[tokio::test]
async fn a_request_bigger_than_the_per_minute_limit_moves_to_the_fallback() {
    let mut h = Harness::new().await;
    h.limits.fallback_model = Some("m/fallback".into());
    h.llm.push_err("boss", per_minute("Limit 8000, Used 0, Requested 9100. Please try again in 1s."));
    h.llm.push("boss", plan());
    let (report, h) = run_kind(h, RunKind::PlanOnly).await;
    assert_eq!(report.reason, StopReason::Planned);
    let models = boss_models(&h);
    assert_eq!(models[..2], ["m/boss", "m/fallback"], "waiting would never help");
    assert!(models[1..].iter().all(|m| m == "m/fallback"), "{models:?}");
    assert!(notices(&h, &report).await.iter().any(|t| t.contains("does not fit")));
}

#[test]
fn a_request_over_the_limit_is_recognised() {
    use wardcode_core::request_over_limit;
    assert_eq!(request_over_limit("Limit 8000, Used 0, Requested 9100. Please try again"), Some((9100, 8000)));
    assert_eq!(request_over_limit("Limit 8000, Used 5710, Requested 2327."), None);
    assert_eq!(request_over_limit("free-models-per-min"), None);
}

#[tokio::test]
async fn a_lost_connection_is_waited_out_on_the_same_model() {
    // Live check 13: a 25-second outage hit every provider at once and ended an
    // hour-long run, after a pointless switch to the fallback model.
    let mut h = Harness::new().await;
    h.limits.fallback_model = Some("m/fallback".into());
    for _ in 0..6 {
        h.llm.push_err("boss", LlmError::Network("error sending request".into()));
    }
    h.llm.push("boss", plan());
    let (report, h) = run_kind(h, RunKind::PlanOnly).await;
    assert_eq!(report.reason, StopReason::Planned);
    let models = boss_models(&h);
    assert!(models.iter().all(|m| m == "m/boss"), "no fallback for a network outage: {models:?}");
}

#[tokio::test]
async fn a_connection_gone_for_good_stops_with_a_clear_message() {
    let mut h = Harness::new().await;
    h.limits.network_waits_secs = vec![0, 0];
    for _ in 0..3 {
        h.llm.push_err("boss", LlmError::Network("error sending request".into()));
    }
    let (report, _) = run_kind(h, RunKind::PlanOnly).await;
    assert!(matches!(&report.reason, StopReason::Error(e) if e.contains("no connection") && e.contains("Check the internet")), "{:?}", report.reason);
}

#[tokio::test]
async fn the_boss_is_told_to_ask_instead_of_inventing_before_the_plan() {
    let h = Harness::new().await;
    h.llm.push("boss", text("1. Console or 2. window? I recommend 1."));
    let (report, _events, h) = h.run_with(vec![]).await;
    assert_eq!(report.reason, StopReason::Question);
    let requests = h.llm.requests.lock().unwrap();
    let system = requests[0].messages[0].content.clone().unwrap_or_default();
    assert!(system.contains("You may not invent anything about the\nproduct yourself"), "{system}");
    assert!(system.contains("ask the\ncustomer with ask_customer"), "{system}");
    assert!(system.contains("One question per call, 2-4 short\noptions"), "{system}");
    assert!(system.contains("Ask as many\nquestions as you need"));
    let plan_tool = requests[0].tools.iter().find(|t| t.name == "create_tasks").unwrap();
    assert!(plan_tool.description.contains("Call it only when nothing important about the product is left to guess"));
    assert!(plan_tool.description.contains("otherwise ask the customer first"));
}

#[tokio::test]
async fn the_boss_asks_with_choices_and_the_run_waits_for_the_answer() {
    let h = Harness::new().await;
    // The text before the call and the question; nothing after it in this turn is run.
    h.llm.push(
        "boss",
        tools(&[(
            "ask_customer",
            json!({"question": "Where should it run?", "options": [
                {"label": "Web page", "description": "opens in a browser"},
                {"label": "Terminal", "description": "a command"}], "recommended": 2}),
        )]),
    );
    let (report, events, h) = h.run_with(vec![]).await;
    assert_eq!(report.reason, StopReason::Question);
    assert_eq!(h.llm.requests.lock().unwrap().len(), 1, "the turn ends at the question");
    let asked = events.iter().find_map(|e| match e {
        Event::Ask(q) => Some(q.clone()),
        _ => None,
    });
    let q = asked.expect("the question reaches the screen");
    assert_eq!(q.question, "Where should it run?");
    assert_eq!(q.options.len(), 2);
    assert_eq!(q.recommended, 1);
    // It also stays in the chat, for the history and the plain mode.
    assert!(events.iter().any(|e| matches!(e, Event::Chat { author, text }
        if author == "boss" && text.contains("2. Terminal ★ — a command"))));
}

#[test]
fn a_question_needs_text_and_two_to_four_options() {
    use wardcode_core::parse_question;
    let ok = parse_question(&json!({"question": "Q?", "options": ["A", {"label": "B", "description": "b"}], "recommended": 9}))
        .unwrap();
    assert_eq!(ok.options[0].label, "A");
    assert_eq!(ok.options[1].description, "b");
    assert_eq!(ok.recommended, 0, "out of range falls back to the first");
    assert!(parse_question(&json!({"question": "", "options": ["A", "B"]})).is_err());
    assert!(parse_question(&json!({"question": "Q?", "options": ["A"]})).is_err());
    assert!(parse_question(&json!({"question": "Q?", "options": ["A", "B", "C", "D", "E"]})).is_err());
    assert!(parse_question(&json!({"question": "Q?", "options": [{"label": " "}, "B"]})).is_err(), "an empty label is not an option");
}

#[tokio::test]
async fn the_boss_does_not_run_tests_on_his_read_only_copy() {
    let h = Harness::new().await;
    h.llm.push("boss", text("Which one?"));
    let (_report, _events, h) = h.run_with(vec![]).await;
    let requests = h.llm.requests.lock().unwrap();
    let system = requests[0].messages[0].content.clone().unwrap_or_default();
    assert!(system.contains("The project is read-only for you"), "{system}");
    assert!(system.contains("Do not copy the project elsewhere to run them"), "{system}");
    assert!(system.contains("never drop
a requirement to keep the plan short"), "{system}");
}

async fn finished_project_team(h: &Harness) -> (Team, String) {
    let project = h.store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let t = h.store.insert_task(&project, "Hello", "x").await.unwrap();
    h.store.update_task(t, "accepted", 0).await.unwrap();
    h.store.set_project_language(&project, "node").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let team = Team::new(
        h.llm.clone(),
        h.provider.clone(),
        h.committer.clone(),
        h.store.clone(),
        project.clone(),
        TeamConfig {
            models: RoleModels { boss: "m/boss".into(), worker: "m/worker".into(), security: "m/sec".into() },
            limits: h.limits.clone(),
        },
        ev_tx,
    )
    .restore()
    .await
    .unwrap();
    (team, project)
}

#[tokio::test]
async fn a_new_request_on_a_finished_project_gets_new_tasks() {
    let mut h = Harness::new().await;
    h.limits.max_turns = 3;
    h.llm.push("boss", tools(&[("create_tasks", json!({"language": "node", "tasks": [{"title": "Dark theme", "description": "neon"}]}))]));
    h.llm.push("boss", text("Planned."));
    h.llm.push("worker", text("On it."));
    let (team, project) = finished_project_team(&h).await;
    let (_human_tx, human_rx) = mpsc::unbounded_channel();
    let (_stop_tx, stop_rx) = watch::channel(false);
    let report = team.run("Add a dark neon theme", human_rx, stop_rx).await;

    let tasks = h.store.tasks(&project).await.unwrap();
    assert_eq!(tasks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Hello", "Dark theme"]);
    assert_ne!(report.reason, StopReason::Completed, "the team works on the new task");
    let requests = h.llm.requests.lock().unwrap();
    assert_eq!(requests[0].model, "m/boss", "the Boss reads the request first");
    let system = requests[0].messages[0].content.clone().unwrap_or_default();
    assert!(system.contains("When every task is\naccepted and the customer asks for more"), "{system}");
}

#[tokio::test]
async fn resuming_a_finished_project_without_a_request_just_reports() {
    let h = Harness::new().await;
    let (team, _project) = finished_project_team(&h).await;
    let (_human_tx, human_rx) = mpsc::unbounded_channel();
    let (_stop_tx, stop_rx) = watch::channel(false);
    let report = team.run("", human_rx, stop_rx).await;
    assert_eq!(report.reason, StopReason::Completed);
    assert!(h.llm.requests.lock().unwrap().is_empty(), "no request spent");
}

#[tokio::test]
async fn a_question_on_a_finished_project_is_answered_and_waits() {
    let h = Harness::new().await;
    h.llm.push("boss", text("It is done; open dist/index.html."));
    let (team, _project) = finished_project_team(&h).await;
    let (_human_tx, human_rx) = mpsc::unbounded_channel();
    let (_stop_tx, stop_rx) = watch::channel(false);
    let report = team.run("Where is the page?", human_rx, stop_rx).await;
    assert_eq!(report.reason, StopReason::Question);
    assert_eq!(h.llm.requests.lock().unwrap().len(), 1);
}

#[test]
fn a_project_name_is_one_short_line() {
    use wardcode_core::project_title;
    assert_eq!(project_title("  «Сайт   WardCode». "), "Сайт WardCode");
    assert_eq!(project_title("\"Timer\"\n"), "Timer");
    assert_eq!(project_title(&"x".repeat(80)).chars().count(), 40);
}

#[tokio::test]
async fn the_first_plan_names_the_project() {
    let h = Harness::new().await;
    h.llm.push("boss", tools(&[("create_tasks", json!({"name": "Hello app", "language": "node", "tasks": [{"title": "Hello", "description": "x"}]}))]));
    let mut h = h;
    h.limits.max_turns = 1;
    let (report, _events, h) = h.run().await;
    let info = h.store.sessions(None).await.unwrap().into_iter().find(|s| s.id == report.project).unwrap();
    assert_eq!(info.label(), "Hello app");
    let requests = h.llm.requests.lock().unwrap();
    let plan = requests[0].tools.iter().find(|t| t.name == "create_tasks").unwrap();
    assert!(plan.parameters["required"].as_array().unwrap().iter().any(|v| v == "name"));
}

#[tokio::test]
async fn the_worker_changes_a_piece_of_a_file_without_writing_it_again() {
    let h = Harness::new().await;
    h.llm.push("boss", tools(&[("create_tasks", json!({"name": "Hello", "language": "node", "tasks": [{"title": "Hello", "description": "x"}]}))]));
    h.llm.push("boss", text("Работай."));
    h.llm.push("worker", tools(&[
        ("write_file", json!({"path": "index.js", "content": "const a = 1;\nconsole.log('hello');\n"})),
        ("edit_file", json!({"path": "index.js", "old_text": "'hello'", "new_text": "'hi'"})),
        ("edit_file", json!({"path": "index.js", "old_text": "nope", "new_text": "x"})),
        ("edit_file", json!({"path": "new.js", "old_text": "a", "new_text": "b"})),
    ]));
    h.llm.push("worker", text("Готово."));
    let mut h = h;
    h.limits.max_turns = 3;
    let (_report, _events, h) = h.run().await;
    assert_eq!(h.sandbox.files.lock().unwrap().get("index.js").unwrap(), "const a = 1;\nconsole.log('hi');\n");
    assert!(!h.sandbox.files.lock().unwrap().contains_key("new.js"));
    let requests = h.llm.requests.lock().unwrap();
    let results: Vec<String> = requests.iter().flat_map(|r| r.messages.iter().filter_map(|m| m.content.clone())).collect();
    assert!(results.iter().any(|c| c.contains("edited index.js")), "the Worker is told the edit worked");
    assert!(results.iter().any(|c| c.contains("not found")), "a wrong piece is explained");
    assert!(results.iter().any(|c| c.contains("use write_file")), "a missing file points to write_file");
    let worker = requests.iter().find(|r| r.tools.iter().any(|t| t.name == "edit_file")).unwrap();
    assert!(worker.tools.iter().any(|t| t.name == "write_file"));
}

#[tokio::test]
async fn the_customers_request_is_kept_when_the_chat_grows_long() {
    let h = Harness::new().await;
    h.llm.push("boss", tools(&[("create_tasks", json!({"name": "Hello", "language": "node", "tasks": [{"title": "Hello", "description": "x"}]}))]));
    h.llm.push("boss", text("Работай."));
    let calls: Vec<(String, serde_json::Value)> =
        (0..45).map(|i| ("run_command".to_string(), json!({"command": format!("echo {i}")}))).collect();
    let calls: Vec<(&str, serde_json::Value)> = calls.iter().map(|(n, a)| (n.as_str(), a.clone())).collect();
    h.llm.push("worker", tools(&calls));
    h.llm.push("worker", text("Готово."));
    let mut h = h;
    h.limits.max_turns = 3;
    let (_report, _events, h) = h.run().await;
    let requests = h.llm.requests.lock().unwrap();
    let later = requests.last().and_then(|r| r.messages.get(1).and_then(|m| m.content.clone())).unwrap();
    assert!(later.contains("Key moments:") && later.contains("Latest messages:"), "{later}");
    assert!(later.contains("[human]: Сделай hello world на Node"), "the customer's request is never lost: {later}");
    assert!(later.contains("[boss]: create_tasks("), "the plan is kept: {later}");
    assert!(!later.contains("echo 3\""), "old command lines are left out: {later}");
    assert!(requests.iter().all(|r| !r.tools.is_empty()), "no extra model request");
}

fn helper_team(h: &Harness) {
    h.llm.push("boss", tools(&[("create_tasks", json!({"name": "Hello", "language": "node", "tasks": [{"title": "Hello", "description": "x"}]}))]));
    h.llm.push("boss", text("Работай."));
    h.sandbox.files.lock().unwrap().insert("index.js".into(), "console.log('hello')".into());
}

fn content_of(r: &wardcode_llm::ChatRequest) -> Vec<String> {
    r.messages.iter().filter_map(|m| m.content.clone()).collect()
}

#[tokio::test]
async fn a_helper_researches_and_only_its_findings_come_back() {
    let h = Harness::new().await;
    helper_team(&h);
    h.llm.push("worker", tools(&[("delegate", json!({"task": "What does index.js print?"}))]));
    h.llm.push("helper", tools(&[
        ("read_file", json!({"path": "index.js"})),
        ("run_command", json!({"command": "node index.js"})),
        ("write_file", json!({"path": "index.js", "content": "pwned"})),
    ]));
    h.llm.push("helper", text("index.js prints hello (line 1)."));
    h.llm.push("worker", text("Понял."));
    let mut h = h;
    h.limits.max_turns = 3;
    let (_report, _events, h) = h.run().await;
    // The helper only read: the file is untouched, its command ran read-only (Boss container).
    assert_eq!(h.sandbox.files.lock().unwrap().get("index.js").unwrap(), "console.log('hello')");
    assert!(h.sandbox.commands.lock().unwrap().contains(&(Role::Boss, "node index.js".to_string())));
    assert!(!h.sandbox.commands.lock().unwrap().contains(&(Role::Worker, "node index.js".to_string())));
    let requests = h.llm.requests.lock().unwrap();
    let helper: Vec<_> = requests.iter().filter(|r| content_of(r)[0].contains("ROLE: HELPER")).collect();
    assert_eq!(helper.len(), 2);
    let names: Vec<&str> = helper[0].tools.iter().map(|t| t.name.as_str()).collect();
    assert!(names.contains(&"read_file") && !names.contains(&"write_file") && !names.contains(&"delegate"), "{names:?}");
    assert!(content_of(helper[1]).iter().any(|c| c.contains("the helper has no tool write_file")));
    // The Worker gets the findings, not the helper's reading.
    let worker_after = requests.iter().filter(|r| content_of(r)[0].contains("ROLE: WORKER")).nth(1).unwrap();
    let all = content_of(worker_after).join("\n");
    assert!(all.contains("Helper's findings:\nindex.js prints hello (line 1)."), "{all}");
    assert!(!all.contains("console.log('hello')"), "the file itself stays with the helper");
}

#[tokio::test]
async fn a_helper_that_keeps_reading_must_answer_at_the_last_step() {
    let h = Harness::new().await;
    helper_team(&h);
    h.llm.push("worker", tools(&[("delegate", json!({"task": "Map the project"}))]));
    for i in 0..wardcode_core::HELPER_STEPS - 1 {
        h.llm.push("helper", tools(&[("run_command", json!({"command": format!("ls {i}")}))]));
    }
    h.llm.push("helper", text("Only index.js."));
    let mut h = h;
    h.limits.max_turns = 3;
    let (_report, _events, h) = h.run().await;
    let requests = h.llm.requests.lock().unwrap();
    let helper: Vec<_> = requests.iter().filter(|r| content_of(r)[0].contains("ROLE: HELPER")).collect();
    assert_eq!(helper.len(), wardcode_core::HELPER_STEPS);
    assert!(helper.last().unwrap().tools.is_empty(), "the last step has no tools");
    assert!(requests.iter().any(|r| content_of(r).iter().any(|c| c.contains("Helper's findings:\nOnly index.js."))));
}

#[tokio::test]
async fn every_role_can_send_a_helper() {
    for role in [Role::Boss, Role::Worker, Role::Security] {
        assert!(wardcode_core::tool_names(role).iter().any(|t| t == "delegate"), "{role:?}");
    }
}

#[tokio::test]
async fn reads_in_one_step_run_at_the_same_time_and_stay_in_order() {
    let h = Harness::new().await;
    helper_team(&h);
    for f in ["a.js", "b.js", "c.js", "d.js"] {
        h.sandbox.files.lock().unwrap().insert(f.into(), format!("// {f}"));
    }
    *h.sandbox.read_delay_ms.lock().unwrap() = 300;
    h.llm.push("worker", tools(&[
        ("read_file", json!({"path": "a.js"})),
        ("read_file", json!({"path": "b.js"})),
        ("read_file", json!({"path": "c.js"})),
        ("read_file", json!({"path": "d.js"})),
        // After a write, a read waits for it and sees the new text.
        ("write_file", json!({"path": "a.js", "content": "// new"})),
        ("read_file", json!({"path": "a.js"})),
    ]));
    h.llm.push("worker", text("Прочитал."));
    let mut h = h;
    h.limits.max_turns = 2;
    let started = std::time::Instant::now();
    let (_report, _events, h) = h.run().await;
    // Four reads at once, then one after the write: about 2 × 300 ms, not 5 × 300 ms.
    // (Each write_file also reads the old text first: one more 300 ms.)
    assert!(started.elapsed() < std::time::Duration::from_millis(1_300), "{:?}", started.elapsed());
    let requests = h.llm.requests.lock().unwrap();
    let after = requests.iter().filter(|r| content_of(r)[0].contains("ROLE: WORKER")).nth(1).unwrap();
    let results: Vec<String> = after
        .messages
        .iter()
        .filter(|m| m.role == wardcode_llm::Role::Tool)
        .filter_map(|m| m.content.clone())
        .collect();
    assert_eq!(results.len(), 6);
    for (i, f) in ["a.js", "b.js", "c.js", "d.js"].iter().enumerate() {
        assert!(results[i].contains(&format!("// {f}")), "{i}: {}", results[i]);
    }
    assert!(results[5].contains("// new"), "the read after the write sees it: {}", results[5]);
}

#[tokio::test]
async fn a_stop_cuts_a_hanging_model_request_short() {
    let h = Harness::new().await;
    helper_team(&h);
    h.llm.hanging.lock().unwrap().push("worker".into());
    let (report, took, h) = h.run_stopped_after(300).await;
    assert_eq!(report.reason, StopReason::Stopped);
    assert!(took < std::time::Duration::from_secs(5), "stopped at once, not after the turn: {took:?}");
    let msgs = h.store.messages(&report.project).await.unwrap();
    assert!(msgs.iter().any(|m| m.content == "Worker interrupted."), "the customer sees who was cut short");
}

#[tokio::test]
async fn a_stop_cuts_a_rate_limit_wait_short() {
    let mut h = Harness::new().await;
    h.limits.rate_limit_wait_secs = 60;
    helper_team(&h);
    h.llm.push_err("worker", LlmError::RateLimited { daily: false, message: "slow down".into() });
    let (report, took, _h) = h.run_stopped_after(300).await;
    assert_eq!(report.reason, StopReason::Stopped);
    assert!(took < std::time::Duration::from_secs(5), "not after the minute's wait: {took:?}");
}

#[tokio::test]
async fn each_agent_sees_the_customers_picture_once() {
    let dir = tempfile::tempdir().unwrap();
    let shot = dir.path().join("shot.png");
    std::fs::write(&shot, b"\x89PNG").unwrap();
    let h = Harness::new().await;
    helper_team(&h);
    h.llm.push("worker", text("Вижу."));
    h.llm.push("worker", text("Ещё раз."));
    let mut h = h;
    h.limits.max_turns = 4;
    let msg = format!("Сделай как тут [image: {}] и [image: {}]", shot.display(), dir.path().join("gone.png").display());
    let (_report, events, h) = h.run_with(vec![&msg]).await;
    let requests = h.llm.requests.lock().unwrap();
    let with_pictures = |role: &str| {
        requests
            .iter()
            .filter(|r| content_of(r)[0].contains(&format!("ROLE: {role}")))
            .map(|r| r.messages.iter().filter(|m| !m.images.is_empty()).count())
            .collect::<Vec<_>>()
    };
    let boss = with_pictures("BOSS");
    assert!(boss.contains(&1), "the Boss saw it: {boss:?}");
    let worker = with_pictures("WORKER");
    assert_eq!(worker.iter().filter(|n| **n == 1).count(), 1, "the Worker saw it once, not every turn: {worker:?}");
    let picture = requests.iter().flat_map(|r| r.messages.iter()).find(|m| !m.images.is_empty()).unwrap();
    assert_eq!(picture.images, vec!["data:image/png;base64,iVBORw==".to_string()]);
    assert!(
        events.iter().any(|e| matches!(e, Event::Notice(t) if t.contains("gone.png") && t.contains("not sent"))),
        "a missing picture is reported"
    );
}

#[tokio::test]
async fn each_agent_gets_the_files_the_customer_pointed_to_once() {
    let h = Harness::new().await;
    helper_team(&h);
    h.llm.push("worker", text("Вижу."));
    h.llm.push("worker", text("Ещё раз."));
    let mut h = h;
    h.limits.max_turns = 4;
    let (_report, _events, h) = h.run_with(vec!["Почини @index.js и @nope.js"]).await;
    let requests = h.llm.requests.lock().unwrap();
    let given = |role: &str| {
        requests
            .iter()
            .filter(|r| content_of(r)[0].contains(&format!("ROLE: {role}")))
            .filter(|r| content_of(r).iter().any(|c| c.contains("=== index.js ===")))
            .count()
    };
    assert_eq!(given("WORKER"), 1, "once, not every turn");
    let files = requests
        .iter()
        .flat_map(content_of)
        .find(|c| c.starts_with("Files the customer pointed to"))
        .unwrap();
    assert!(files.contains("console.log('hello')"), "{files}");
    assert!(files.contains("=== nope.js ===\n(could not read it"), "{files}");
}

#[tokio::test]
async fn background_commands_start_report_stop_and_end_with_the_run() {
    let h = Harness::new().await;
    helper_team(&h);
    h.llm.push("worker", tools(&[
        ("start_background", json!({"command": "npm run dev"})),
        ("start_background", json!({"command": "npm run watch"})),
        ("background_output", json!({"id": 1})),
        ("background_output", json!({"id": 1})),
        ("stop_background", json!({"id": 1})),
        ("background_output", json!({"id": 9})),
    ]));
    h.llm.push("worker", text("Сервер проверил."));
    let mut h = h;
    h.limits.max_turns = 2;
    let (_report, _events, h) = h.run().await;
    let commands: Vec<(Role, String)> = h.sandbox.commands.lock().unwrap().clone();
    let ran = |part: &str| commands.iter().filter(|(r, c)| *r == Role::Worker && c.contains(part)).count();
    assert_eq!(ran("setsid sh -c 'npm run dev'"), 1);
    assert_eq!(ran("WARD-BG-STATE"), 2, "the output is read again, not refused as a repeat");
    assert_eq!(ran("/tmp/wardcode-bg/1.pid 2>/dev/null); if [ -n \"$P\" ]; then kill"), 1, "#1 stopped by the Worker");
    assert_eq!(ran("/tmp/wardcode-bg/2.pid 2>/dev/null); if [ -n \"$P\" ]; then kill"), 1, "#2 stopped when the run ended");
    let requests = h.llm.requests.lock().unwrap();
    let all: String = requests.iter().flat_map(content_of).collect::<Vec<_>>().join("\n");
    assert!(all.contains("started #1 in the background: npm run dev"), "{all}");
    assert!(all.contains("no background command #9 in this run"), "{all}");
}
