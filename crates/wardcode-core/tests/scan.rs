//! Rule-based scanners in acceptance (D-046).
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::scan::{bandit_command, bandit_issues, find_secrets, secret_issues};
use wardcode_core::verify::WorkChange;
use wardcode_core::{Event, Limits, RoleModels, Team, TeamConfig};
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

// Built at run time so this file itself holds no key-shaped text.
fn fake(prefix: &str, n: usize) -> String {
    format!("{prefix}{}", "a1B2c3D4e5".repeat(n / 10 + 1).chars().take(n).collect::<String>())
}

#[test]
fn keys_are_found_by_kind_and_line_never_copied() {
    let text = format!(
        "import os\nOPENROUTER = '{}'\nAWS = \"{}\"\nKEY = os.environ['GROQ_API_KEY']\n-----BEGIN RSA PRIVATE KEY-----\n",
        fake("sk-or-v1-", 40),
        fake("AKIA", 16).to_uppercase()
    );
    let found = find_secrets(&text);
    assert_eq!(found, [(2, "OpenRouter API key"), (3, "AWS access key"), (5, "private key")]);
    let issues = secret_issues("app/settings.py", &text);
    assert_eq!(issues[0].title, "Scanner: possible OpenRouter API key in app/settings.py:2");
    assert!(issues.iter().all(|i| !i.details.contains("a1B2c3") && !i.title.contains("a1B2c3")), "the key is never repeated");
}

#[test]
fn placeholders_short_values_and_lookalikes_are_not_keys() {
    let text = format!(
        "KEY = 'sk-or-v1-xxxxxxxxxxxxxxxxxxxxxxxx'\nKEY = 'sk-or-v1-your-key-here-please-fill'\nTEST = 'sk-or-v1-0123456789abcdef'\nname = 'mygsk_{}'\n",
        "a".repeat(40)
    );
    assert!(find_secrets(&text).is_empty(), "{:?}", find_secrets(&text));
}

#[test]
fn bandit_is_installed_when_needed_and_its_output_read() {
    let c = bandit_command(&["calc.py", "it's.py"]);
    assert!(c.contains("python -m pip install --user -q bandit") && c.contains("-- 'calc.py' 'it'\\''s.py'"), "{c}");
    let out = "noise\nWARD-BANDIT-READY\ncalc.py:12: B602 subprocess call with shell=True identified\nnot an issue line\n";
    let issues = bandit_issues(out);
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].title, "Scanner (bandit): B602 at calc.py:12");
    assert!(issues[0].details.contains("shell=True"));
    assert!(bandit_issues("calc.py:12: B602 before the mark is ignored").is_empty());
}

/// The Worker writes a key into the code; the scanner reports it at once; the Worker
/// removes it; the finding closes by itself.
#[tokio::test]
async fn a_key_in_the_code_is_reported_and_closes_once_removed() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "go", "tasks": [{"title": "Client", "description": "d"}]}))]));
    let key = fake("sk-or-v1-", 40);
    llm.push("worker", tools(&[("write_file", json!({"path": "client.go", "content": format!("const key = \"{key}\"\n")}))]));
    llm.push("worker", tools(&[("write_file", json!({"path": "client.go", "content": "var key = os.Getenv(\"OPENROUTER_API_KEY\")\n"}))]));
    // Security looks without a word, so the Worker gets the next turn to fix it.
    llm.push("security", tools(&[]));
    let sandbox = Arc::new(FakeSandbox::default());
    let committer = Arc::new(FakeCommitter::default());
    *committer.changes.lock().unwrap() = Some(vec![WorkChange { path: "client.go".into(), before: None }]);
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    // Boss plans, Worker writes the key, Security looks (open finding), Worker fixes it.
    let limits = Limits { rate_limit_wait_secs: 0, max_turns: 4, max_tool_steps: 1, ..Limits::default() };
    Team::new(
        llm.clone(),
        Arc::new(FakeProvider { sandbox, languages: Default::default() }),
        committer,
        store.clone(),
        project.clone(),
        TeamConfig { models: RoleModels::same("m"), limits },
        ev_tx,
    )
    .run("client", h_rx, s_rx)
    .await;
    let findings = store.findings(&project).await.unwrap();
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].title, "Scanner: possible OpenRouter API key in client.go:1");
    assert_eq!(findings[0].status, "closed", "the second write removed it");
    assert_eq!(findings[0].closed_note.as_deref(), Some("no longer found by the scanner"));
    let mut events = vec![];
    while let Ok(e) = ev_rx.try_recv() {
        events.push(e);
    }
    assert!(events.iter().any(|e| matches!(e, Event::Notice(n) if n.starts_with("Scanner: possible OpenRouter API key"))));
    // The scanner never repeats the key: not in the finding, not in the chat notices.
    let secret = &key["sk-or-v1-".len()..];
    assert!(!findings[0].title.contains(secret) && !findings[0].details.contains(secret));
    assert!(events.iter().all(|e| !matches!(e, Event::Notice(n) if n.contains(secret))));
}
