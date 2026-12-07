//! Talking to the Boss before any team exists.
//!
//! The point of the talk is that working out what to build costs nothing: no
//! container, no plan, no Worker, and a question is an ordinary message instead of
//! the end of a run.

#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};
use wardcode_core::{Limits, Report, RoleModels, RunKind, StopReason, Team, TeamConfig};
use wardcode_store::Store;

struct Talk {
    report: Report,
    llm: Arc<FakeLlm>,
    store: Store,
    project: String,
}

/// Run a talk. `later` is sent once the Boss has answered at least `after` times, so
/// a second turn can be tested without guessing at timing.
async fn talk(llm: Arc<FakeLlm>, later: Option<(&'static str, usize)>) -> Talk {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (h_tx, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);

    if let Some((text, after)) = later {
        let llm = llm.clone();
        // The sender moves into the task and is dropped when it is done, which closes
        // the channel and ends the talk. With nothing more to send, close it now:
        // otherwise the Boss waits for a customer who will never type again.
        tokio::spawn(async move {
            for _ in 0..200 {
                if llm.requests.lock().unwrap().len() >= after {
                    let _ = h_tx.send(text.to_string());
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            // Give up rather than hang: dropping the sender ends the talk.
        });
    } else {
        drop(h_tx);
    }

    let limits = Limits { rate_limit_wait_secs: 0, retry_waits_secs: vec![0, 0, 0], ..Limits::default() };
    let report = Team::new(
        llm.clone(),
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store.clone(),
        project.clone(),
        TeamConfig { models: RoleModels::same("m"), limits },
        ev_tx,
    )
    .with_kind(RunKind::Talk)
    .run("сделай калькулятор", h_rx, s_rx)
    .await;

    Talk { report, llm, store, project }
}

fn offered(t: &Talk, turn: usize) -> Vec<String> {
    t.llm.requests.lock().unwrap()[turn].tools.iter().map(|x| x.name.clone()).collect()
}

#[tokio::test]
async fn the_talking_boss_cannot_start_the_team_however_much_it_wants_to() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", text("Где он должен работать?"));
    let t = talk(llm, None).await;

    let tools = offered(&t, 0);
    for forbidden in ["create_tasks", "write_file", "edit_file", "run_command", "look", "delegate", "ask_customer"] {
        assert!(!tools.contains(&forbidden.to_string()), "{forbidden} must not be within reach: {tools:?}");
    }
    assert!(tools.contains(&"propose_start".to_string()), "but asking to begin must be: {tools:?}");
    assert!(tools.contains(&"web_search".to_string()), "and reading about the world: {tools:?}");
}

#[tokio::test]
async fn a_plain_answer_does_not_end_the_talk_the_way_a_question_ends_a_run() {
    // The whole reason for the talk: before it, a Boss that answered with text
    // instead of a plan ended the run with StopReason::Question, so every question
    // cost a run.
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", text("Где он должен работать — в окне, в браузере или в терминале?"));
    let t = talk(llm, None).await;

    assert_ne!(t.report.reason, StopReason::Question, "a question is not the end of anything here");
    assert_eq!(t.report.reason, StopReason::Stopped, "it ended only because nobody was left to talk to");
}

#[tokio::test]
async fn each_message_gets_an_answer_in_the_same_run() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", text("Где он должен работать?"));
    llm.push("boss", text("А какие действия он должен уметь?"));
    let t = talk(llm, Some(("оконное приложение", 1))).await;

    assert!(t.llm.requests.lock().unwrap().len() >= 2, "the second message was answered too");
    let runs = t.store.runs(&t.project).await.unwrap();
    assert_eq!(runs.len(), 1, "both answers came out of one run, not one run each");
}

#[tokio::test]
async fn proposing_the_start_ends_the_talk_with_what_was_understood() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("propose_start", json!({"summary": "научный калькулятор, окно на Python"}))]));
    let t = talk(llm, None).await;

    match &t.report.reason {
        StopReason::ProposedStart { summary } => {
            assert_eq!(summary, "научный калькулятор, окно на Python");
        }
        other => panic!("expected the Boss to ask to start, got {other:?}"),
    }
    assert!(t.report.reason_text().contains("научный калькулятор"), "the customer reads it back: {}", t.report.reason_text());
}

#[tokio::test]
async fn an_empty_summary_is_refused_so_the_customer_is_never_asked_to_agree_to_nothing() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("propose_start", json!({"summary": "   "}))]));
    llm.push("boss", text("Простите, уточню ещё раз: что это за программа?"));
    let t = talk(llm, None).await;

    assert_ne!(
        t.report.reason,
        StopReason::ProposedStart { summary: String::new() },
        "an empty proposal is not a proposal"
    );
    let said = t.llm.requests.lock().unwrap().len();
    assert!(said >= 2, "the Boss was told off and carried on talking");
}

#[tokio::test]
async fn a_talk_builds_nothing() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("propose_start", json!({"summary": "калькулятор"}))]));
    let t = talk(llm, None).await;

    assert!(t.store.tasks(&t.project).await.unwrap().is_empty(), "no plan");
    assert!(t.store.findings(&t.project).await.unwrap().is_empty(), "nobody reviewed anything");
    assert_eq!(t.report.cost, 0.0, "and the fake model charged nothing");
}

#[tokio::test]
async fn what_was_said_is_kept_for_the_team_to_read_later() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", text("Где он должен работать?"));
    llm.push("boss", tools(&[("propose_start", json!({"summary": "оконный калькулятор"}))]));
    let t = talk(llm, Some(("оконное приложение", 1))).await;

    let said: Vec<String> = t.store.messages(&t.project).await.unwrap().into_iter().map(|m| m.content).collect();
    let all = said.join("\n");
    assert!(all.contains("сделай калькулятор"), "the idea is there: {all}");
    assert!(all.contains("Где он должен работать?"), "the Boss's question is there: {all}");
    assert!(all.contains("оконное приложение"), "and the answer: {all}");
}

// ---------- when nobody is at the screen ----------

/// A run with no one to answer: `wardcode run` without a terminal.
async fn unattended(llm: Arc<FakeLlm>) -> (Report, Store, String) {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (h_tx, h_rx) = mpsc::unbounded_channel();
    drop(h_tx);
    let (_s, s_rx) = watch::channel(false);
    let limits = Limits { rate_limit_wait_secs: 0, retry_waits_secs: vec![0, 0, 0], ..Limits::default() };
    let report = Team::new(
        llm,
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store.clone(),
        project.clone(),
        TeamConfig { models: RoleModels::same("m"), limits },
        ev_tx,
    )
    .with_kind(RunKind::PlanOnly)
    .with_unattended(true)
    .run("консольный калькулятор", h_rx, s_rx)
    .await;
    (report, store, project)
}

#[tokio::test]
async fn with_nobody_to_answer_the_boss_is_given_no_way_to_ask() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))]));
    let (report, _store, _p) = unattended(llm.clone()).await;

    let offered: Vec<String> = llm.requests.lock().unwrap()[0].tools.iter().map(|t| t.name.clone()).collect();
    assert!(!offered.contains(&"ask_customer".to_string()), "nothing to ask with: {offered:?}");
    assert!(offered.contains(&"create_tasks".to_string()), "but it can still plan: {offered:?}");
    assert_eq!(report.reason, StopReason::Planned, "and it got to a plan");
}

#[tokio::test]
async fn with_nobody_to_answer_the_boss_is_told_to_decide_for_itself() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))]));
    let (_report, _store, _p) = unattended(llm.clone()).await;

    let system = llm.requests.lock().unwrap()[0].messages[0].content.clone().unwrap_or_default();
    assert!(system.contains("NOBODY IS THERE TO ANSWER"), "the Boss is told plainly");
    assert!(system.contains("Decide every unclear thing yourself"), "and what to do about it");
}

#[tokio::test]
async fn with_someone_at_the_screen_the_boss_may_still_ask() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))]));
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (h_tx, h_rx) = mpsc::unbounded_channel();
    drop(h_tx);
    let (_s, s_rx) = watch::channel(false);
    Team::new(
        llm.clone(),
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store,
        project,
        TeamConfig { models: RoleModels::same("m"), limits: Limits { rate_limit_wait_secs: 0, ..Limits::default() } },
        ev_tx,
    )
    .with_kind(RunKind::PlanOnly)
    .run("консольный калькулятор", h_rx, s_rx)
    .await;

    let offered: Vec<String> = llm.requests.lock().unwrap()[0].tools.iter().map(|t| t.name.clone()).collect();
    assert!(offered.contains(&"ask_customer".to_string()), "the owner is there to answer: {offered:?}");
}
