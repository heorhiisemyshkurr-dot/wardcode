//! A provider that takes the request and then stops answering.
//!
//! This is not the same as having no connection, and the two need different
//! answers. With no connection, changing model would not help, so the run waits on
//! the same one. With a provider gone quiet, waiting is what hangs the run, so it is
//! retried a few times and then left for another model.

#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};
use wardcode_core::{Limits, Report, RoleModels, RunKind, StopReason, Team, TeamConfig};
use wardcode_llm::LlmError;
use wardcode_store::Store;

fn quiet() -> LlmError {
    LlmError::Timeout("request timed out after 300s".into())
}

fn offline() -> LlmError {
    LlmError::Network("dns error: no such host".into())
}

fn plan() -> wardcode_llm::ChatResponse {
    tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))])
}

async fn run(llm: Arc<FakeLlm>) -> Report {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    // Every wait set to zero: the test is about which path is taken, not how long
    // each pause lasts.
    let limits = Limits {
        rate_limit_wait_secs: 0,
        retry_waits_secs: vec![0, 0, 0],
        timeout_waits_secs: vec![0],
        network_waits_secs: vec![0, 0, 0],
        fallback_model: Some("openrouter/free".into()),
        ..Limits::default()
    };
    Team::new(
        llm,
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store,
        project,
        TeamConfig { models: RoleModels::same("nvidia/glm-5.3-flash:free"), limits },
        ev_tx,
    )
    .with_kind(RunKind::PlanOnly)
    .run("x", h_rx, s_rx)
    .await
}

fn models(llm: &FakeLlm) -> Vec<String> {
    llm.requests.lock().unwrap().iter().map(|r| r.model.clone()).collect()
}

#[tokio::test]
async fn a_provider_gone_quiet_is_retried_once_and_then_left_for_another_model() {
    // Measured on two real runs: a model that went quiet was retried three times at
    // the full request timeout, and each run lost 1222 s — 300 s of waiting four times
    // over, plus the pauses — before the switch. One retry is the whole patience now:
    // the model has already had its five minutes.
    let llm = Arc::new(FakeLlm::default());
    // The first attempt and its one retry, both on the agent's own model.
    for _ in 0..2 {
        llm.push_err("boss", quiet());
    }
    llm.push("boss", plan());

    let report = run(llm.clone()).await;
    assert_eq!(report.reason, StopReason::Planned, "the run recovered instead of hanging");

    let m = models(&llm);
    assert_eq!(
        m[..2].iter().filter(|x| *x == "nvidia/glm-5.3-flash:free").count(),
        2,
        "the first attempt and exactly one retry on its own model: {m:?}"
    );
    assert!(m[2..].iter().all(|x| x == "openrouter/free"), "then moved on rather than waiting again: {m:?}");
}

#[tokio::test]
async fn one_slow_answer_is_waited_for_not_abandoned() {
    let llm = Arc::new(FakeLlm::default());
    llm.push_err("boss", quiet());
    llm.push("boss", plan());

    let report = run(llm.clone()).await;
    assert_eq!(report.reason, StopReason::Planned);

    let m = models(&llm);
    assert!(m.len() >= 2, "it tried again: {m:?}");
    assert!(m.iter().all(|x| x == "nvidia/glm-5.3-flash:free"), "one hiccup does not cost the model: {m:?}");
}

#[tokio::test]
async fn a_lost_connection_keeps_the_model_because_changing_it_would_not_help() {
    let llm = Arc::new(FakeLlm::default());
    for _ in 0..3 {
        llm.push_err("boss", offline());
    }
    llm.push("boss", plan());

    let report = run(llm.clone()).await;
    assert_eq!(report.reason, StopReason::Planned);

    let m = models(&llm);
    assert!(m.iter().all(|x| x == "nvidia/glm-5.3-flash:free"), "no fallback when the line is down: {m:?}");
}

#[tokio::test]
async fn a_provider_that_never_comes_back_ends_the_run_with_a_reason() {
    let llm = Arc::new(FakeLlm::default());
    for _ in 0..20 {
        llm.push_err("boss", quiet());
    }

    let report = run(llm.clone()).await;
    match &report.reason {
        StopReason::Error(message) => {
            assert!(message.contains("stopped answering"), "the owner is told what happened: {message}");
        }
        other => panic!("expected the run to end with a reason, got {other:?}"),
    }
}

// ---------- the fallback has to be a model there is a key for ----------

/// The same run, but the client says which providers have a key.
async fn run_with_keys(llm: Arc<FakeLlm>, keys: Vec<&'static str>, fallback: &str) -> Report {
    *llm.providers.lock().unwrap() = keys;
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let limits = Limits {
        rate_limit_wait_secs: 0,
        retry_waits_secs: vec![0, 0, 0],
        timeout_waits_secs: vec![0],
        network_waits_secs: vec![0, 0, 0],
        fallback_model: Some(fallback.into()),
        ..Limits::default()
    };
    Team::new(
        llm,
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store,
        project,
        TeamConfig { models: RoleModels::same("nvidia/z-ai/glm-5.3-flash"), limits },
        ev_tx,
    )
    .with_kind(RunKind::PlanOnly)
    .run("x", h_rx, s_rx)
    .await
}

#[tokio::test]
async fn a_fallback_there_is_no_key_for_is_not_used() {
    // What actually killed a real run: the only key was NVIDIA, the fallback was
    // openrouter/free, the NVIDIA model started failing, and the team walked into a
    // provider it could not talk to.
    let llm = Arc::new(FakeLlm::default());
    // The first attempt and its one retry, both on the agent's own model.
    for _ in 0..2 {
        llm.push_err("boss", quiet());
    }
    llm.push("boss", plan());

    let report = run_with_keys(llm.clone(), vec!["nvidia"], "openrouter/openrouter/free").await;

    let m = models(&llm);
    assert!(m.iter().all(|x| x == "nvidia/z-ai/glm-5.3-flash"), "it never switched to a keyless model: {m:?}");
    match &report.reason {
        StopReason::Error(message) => {
            assert!(message.contains("no OpenRouter key"), "it names what is missing: {message}");
            assert!(message.contains("wardcode auth login openrouter"), "and how to fix it: {message}");
            assert!(message.contains("fallback_model"), "and the other way out: {message}");
        }
        other => panic!("expected the run to stop with a reason, got {other:?}"),
    }
}

#[tokio::test]
async fn a_fallback_there_is_a_key_for_is_still_used() {
    let llm = Arc::new(FakeLlm::default());
    // The first attempt and its one retry, both on the agent's own model.
    for _ in 0..2 {
        llm.push_err("boss", quiet());
    }
    llm.push("boss", plan());

    let report = run_with_keys(llm.clone(), vec!["nvidia", "openrouter"], "openrouter/openrouter/free").await;
    assert_eq!(report.reason, StopReason::Planned, "the run recovered");

    let m = models(&llm);
    assert!(m.iter().any(|x| x == "openrouter/openrouter/free"), "it moved to the model it can reach: {m:?}");
}

#[tokio::test]
async fn a_client_that_does_not_say_which_keys_it_has_is_trusted() {
    // Most tests use a double that answers everything; the check must not get in
    // their way.
    let llm = Arc::new(FakeLlm::default());
    // The first attempt and its one retry, both on the agent's own model.
    for _ in 0..2 {
        llm.push_err("boss", quiet());
    }
    llm.push("boss", plan());

    let report = run_with_keys(llm.clone(), vec![], "openrouter/openrouter/free").await;
    assert_eq!(report.reason, StopReason::Planned);
    assert!(models(&llm).iter().any(|x| x == "openrouter/openrouter/free"));
}

#[tokio::test]
async fn the_retry_after_a_timeout_does_not_get_another_full_five_minutes() {
    // The model answers the first call with a timeout and then never answers at all.
    // Without a deadline of its own the retry would hang for as long as the provider
    // allows; with one the run finds out in seconds and says so.
    let llm = Arc::new(FakeLlm::default());
    llm.push_err("boss", quiet());
    llm.hang_from.lock().unwrap().insert("boss".into(), 2);

    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let limits = Limits {
        retry_waits_secs: vec![0, 0, 0],
        timeout_waits_secs: vec![0],
        timeout_retry_secs: 1,
        // Nowhere to move to, so the run must end with the reason rather than hide it.
        fallback_model: None,
        ..Limits::default()
    };
    let started = std::time::Instant::now();
    let report = Team::new(
        llm,
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store,
        project,
        TeamConfig { models: RoleModels::same("nvidia/z-ai/glm-5.3-flash"), limits },
        ev_tx,
    )
    .with_kind(RunKind::PlanOnly)
    .run("x", h_rx, s_rx)
    .await;
    let took = started.elapsed();

    match &report.reason {
        StopReason::Error(message) => {
            assert!(message.contains("no answer in 1 s on the retry"), "it says the retry was cut short: {message}");
        }
        other => panic!("expected the run to end with a reason, got {other:?}"),
    }
    assert!(took.as_secs() < 10, "the retry was cut at its deadline, not left hanging: {took:?}");
}
