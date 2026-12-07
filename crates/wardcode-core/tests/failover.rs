//! Moving to another provider when one runs out of requests for the day (D-038).
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::{Limits, Report, RoleModels, RunKind, StopReason, Team, TeamConfig};
use wardcode_llm::LlmError;
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

fn daily() -> LlmError {
    LlmError::RateLimited { daily: true, message: "free-models-per-day".into() }
}

fn plan() -> wardcode_llm::ChatResponse {
    tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))])
}

async fn run(llm: Arc<FakeLlm>, backups: Vec<String>) -> (Report, Store) {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let limits = Limits { rate_limit_wait_secs: 0, retry_waits_secs: vec![0, 0, 0], backup_models: backups, ..Limits::default() };
    let report = Team::new(
        llm,
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store.clone(),
        project,
        // OpenRouter models have no prefix; Groq's are "groq:<id>".
        TeamConfig { models: RoleModels::same("nvidia/nemotron:free"), limits },
        ev_tx,
    )
    .with_kind(RunKind::PlanOnly)
    .run("x", h_rx, s_rx)
    .await;
    (report, store)
}

fn models(llm: &FakeLlm) -> Vec<String> {
    llm.requests.lock().unwrap().iter().map(|r| r.model.clone()).collect()
}

#[tokio::test]
async fn a_spent_provider_hands_over_to_the_next_one() {
    let llm = Arc::new(FakeLlm::default());
    llm.push_err("boss", daily());
    llm.push("boss", plan());
    let (report, store) = run(llm.clone(), vec!["groq:openai/gpt-oss-120b".into()]).await;
    assert_eq!(report.reason, StopReason::Planned, "the run went on");
    let m = models(&llm);
    assert_eq!(m[0], "nvidia/nemotron:free");
    assert!(m[1..].iter().all(|x| x == "groq:openai/gpt-oss-120b"), "every later request uses Groq: {m:?}");
    let notices: Vec<String> = store.messages(&report.project).await.unwrap().into_iter().filter(|x| x.kind == "notice").map(|x| x.content).collect();
    assert!(notices.iter().any(|n| n.contains("OpenRouter's daily limit is reached: switching to Groq")), "{notices:?}");
}

#[tokio::test]
async fn without_a_backup_provider_the_run_stops_at_the_daily_limit() {
    for backups in [vec![], vec!["openrouter/free".to_string()]] {
        let llm = Arc::new(FakeLlm::default());
        llm.push_err("boss", daily());
        let (report, _) = run(llm.clone(), backups.clone()).await;
        assert_eq!(report.reason, StopReason::DailyLimit { provider: "openrouter".into() }, "{backups:?}: a backup on the same provider does not help");
        assert_eq!(models(&llm).len(), 1);
    }
}

#[tokio::test]
async fn when_every_provider_is_spent_the_run_stops() {
    let llm = Arc::new(FakeLlm::default());
    llm.push_err("boss", daily());
    llm.push_err("boss", daily());
    let (report, _) = run(llm.clone(), vec!["groq:openai/gpt-oss-120b".into()]).await;
    assert_eq!(report.reason, StopReason::DailyLimit { provider: "groq".into() }, "the last provider that ran out is named");
    assert_eq!(models(&llm), ["nvidia/nemotron:free", "groq:openai/gpt-oss-120b"]);
}

#[test]
fn the_report_names_the_provider_that_ran_out() {
    let r = |p: &str| Report {
        project: "p".into(),
        reason: StopReason::DailyLimit { provider: p.into() },
        tasks: vec![],
        open_findings: vec![],
        requests: 0,
        tokens: 0,
        cost: 0.0,
        time: Default::default(),
    }
    .render();
    // Seen live: Groq ran out but the report said OpenRouter.
    assert!(r("groq").contains("Groq daily limit") && !r("groq").contains("$10"));
    assert!(r("openrouter").contains("OpenRouter daily request limit") && r("openrouter").contains("$10"));
}
