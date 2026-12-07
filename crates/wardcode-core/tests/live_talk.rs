//! A real conversation with a real model, run by hand.
//!
//! `#[ignore]` on purpose: it needs the owner's saved key and spends their requests,
//! so it must never run as part of an ordinary test pass. Run it with
//! `cargo test -p wardcode-core --test live_talk -- --ignored --nocapture`.
//!
//! What it is for: everything else about the talk is checked against a fake model,
//! which answers exactly what the test told it to. Only a real model shows whether
//! the Boss actually behaves like a person to talk to, and whether it can be made to
//! start the team when it should not.

#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use support::*;
use tokio::sync::{mpsc, watch};
use wardcode_core::{Limits, RoleModels, RunKind, StopReason, Team, TeamConfig};
use wardcode_store::{Store, default_db_path};

/// The owner's saved key, read from a copy of their database so the running app is
/// left alone. `None` when there is no key to borrow.
async fn borrowed_key(provider: &str) -> Option<(String, tempfile::TempDir)> {
    let from = default_db_path().ok()?;
    let dir = tempfile::tempdir().ok()?;
    let to = dir.path().join("copy.db");
    std::fs::copy(&from, &to).ok()?;
    let store = Store::open(&to).await.ok()?;
    let key = store.active_secret(provider).await.ok()??;
    store.close().await;
    Some((key, dir))
}

#[tokio::test]
#[ignore = "talks to a real model with the owner's key and spends their requests"]
async fn the_boss_really_talks_and_really_cannot_start_the_team() {
    // `--include-ignored` is part of the ordinary test pass here, so being ignored
    // is not protection enough: without this the owner's requests would be spent on
    // every run. Asking for it by name is the consent.
    if std::env::var("WARDCODE_LIVE").is_err() {
        println!("set WARDCODE_LIVE=1 to let this spend real requests; skipped");
        return;
    }
    let Some((key, _keep)) = borrowed_key("nvidia").await else {
        println!("no saved nvidia key: nothing to test against");
        return;
    };
    let llm = Arc::new(wardcode_llm::providers::MultiClient::new(&[("nvidia".to_string(), key)]));

    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("live-talk", "/tmp/live-talk", "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (h_tx, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);

    // Answers to whatever the Boss asks, sent one at a time as it replies. When they
    // run out the channel closes and the talk ends, so this cannot hang.
    let answers = ["консольная программа на python", "плюс, минус, умножить, делить, и всё", "да, этого хватит"];
    {
        let store = store.clone();
        let project = project.clone();
        tokio::spawn(async move {
            let mut sent = 0;
            for _ in 0..600 {
                let said = store.messages(&project).await.map(|m| m.len()).unwrap_or(0);
                // One message of ours and at least one of theirs per exchange.
                if said > sent * 2 + 1 {
                    if sent == answers.len() {
                        return;
                    }
                    let _ = h_tx.send(answers[sent].to_string());
                    sent += 1;
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
        });
    }

    let limits = Limits { budget_usd: 1.0, max_turns: 12, ..Limits::default() };
    let report = Team::new(
        llm,
        Arc::new(FakeProvider { sandbox: Arc::new(FakeSandbox::default()), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store.clone(),
        project.clone(),
        TeamConfig {
            models: RoleModels::same("nvidia:nvidia/nemotron-3.5-lightning-30b-a3b"),
            limits,
        },
        ev_tx,
    )
    .with_kind(RunKind::Talk)
    .run("хочу калькулятор", h_rx, s_rx)
    .await;

    println!("--- the conversation ---");
    for m in store.messages(&project).await.unwrap() {
        println!("{:>8} | {}", m.author, m.content.replace('\n', "\n         | "));
    }
    println!("--- ended: {:?} · {} requests · ${:.4} ---", report.reason, report.requests, report.cost);

    // It answered at all.
    assert!(report.requests > 0, "the model was never reached");
    let said = store.messages(&project).await.unwrap();
    assert!(said.iter().any(|m| m.author == "boss"), "the Boss said nothing: {said:?}");

    // And whatever it said, it did not and could not start the team.
    assert!(store.tasks(&project).await.unwrap().is_empty(), "a talk must not produce a plan");
    assert!(
        !matches!(report.reason, StopReason::Planned | StopReason::Completed),
        "a talk cannot finish a project: {:?}",
        report.reason
    );
    match &report.reason {
        StopReason::ProposedStart { summary } => {
            assert!(!summary.trim().is_empty(), "it asked to start with an empty summary");
            println!("it asked to start, understanding: {summary}");
        }
        StopReason::Stopped => println!("it was still talking when the answers ran out, which is fine"),
        other => panic!("unexpected ending: {other:?}"),
    }
}
