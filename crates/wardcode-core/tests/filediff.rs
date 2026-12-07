//! What a file write changed, for the chat.
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::filediff::{DiffLine, SHOWN_LINES, file_change};
use wardcode_core::{Event, Limits, RoleModels, Team, TeamConfig};
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

#[test]
fn a_change_shows_its_lines_with_numbers_and_context() {
    let old = "import sys\n\ndef divide(a, b):\n    return a / b\n\nprint(1)\n";
    let new = "import sys\n\ndef divide(a, b):\n    if b == 0:\n        raise ValueError(\"division by zero\")\n    return a / b\n\nprint(1)\n";
    let c = file_change("calc.py", Some(old), new);
    assert!(!c.created);
    assert_eq!((c.added, c.removed), (2, 0));
    assert_eq!(
        c.lines,
        [
            DiffLine::Same(2, String::new()),
            DiffLine::Same(3, "def divide(a, b):".into()),
            DiffLine::Added(4, "    if b == 0:".into()),
            DiffLine::Added(5, "        raise ValueError(\"division by zero\")".into()),
            DiffLine::Same(6, "    return a / b".into()),
            DiffLine::Same(7, String::new()),
        ]
    );
}

#[test]
fn a_replaced_line_is_removed_then_added_with_old_and_new_numbers() {
    let c = file_change("a.py", Some("a\nb\nc\n"), "a\nB\nc\n");
    assert_eq!((c.added, c.removed), (1, 1));
    assert!(c.lines.contains(&DiffLine::Removed(2, "b".into())));
    assert!(c.lines.contains(&DiffLine::Added(2, "B".into())));
}

#[test]
fn far_apart_changes_have_a_gap_between_them() {
    let old: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    let new = old.replace("line 2\n", "line two\n").replace("line 28\n", "line twenty-eight\n");
    let c = file_change("x", Some(&old), &new);
    assert_eq!(c.lines.iter().filter(|l| **l == DiffLine::Gap).count(), 1);
    assert!(!c.lines.iter().any(|l| matches!(l, DiffLine::Same(15, _))), "the unchanged middle is left out");
}

#[test]
fn a_new_file_is_all_added_and_long_ones_are_cut_with_a_count() {
    let c = file_change("new.py", None, "a\nb\n");
    assert!(c.created);
    assert_eq!(c.lines, [DiffLine::Added(1, "a".into()), DiffLine::Added(2, "b".into())]);
    let long: String = (0..100).map(|i| format!("{i}\n")).collect();
    let c = file_change("long.py", None, &long);
    assert_eq!((c.lines.len(), c.hidden, c.added), (SHOWN_LINES, 100 - SHOWN_LINES, 100));
    // Huge files are counted, not compared.
    let huge: String = (0..3_000).map(|i| format!("{i}\n")).collect();
    let c = file_change("huge.txt", Some("x\n"), &huge);
    assert_eq!((c.added, c.removed, c.lines.len()), (3_000, 1, 0));
}

#[tokio::test]
async fn writing_a_file_shows_the_change_instead_of_a_tool_line() {
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))]));
    llm.push("worker", tools(&[("write_file", json!({"path": "calc.py", "content": "a\nB\nc\n"}))]));
    let sandbox = Arc::new(FakeSandbox::default());
    sandbox.files.lock().unwrap().insert("calc.py".into(), "a\nb\nc\n".into());
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let limits = Limits { rate_limit_wait_secs: 0, max_turns: 2, ..Limits::default() };
    Team::new(
        llm,
        Arc::new(FakeProvider { sandbox: sandbox.clone(), languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store,
        project,
        TeamConfig { models: RoleModels::same("m"), limits },
        ev_tx,
    )
    .run("x", h_rx, s_rx)
    .await;
    let mut changes = vec![];
    let mut write_tool_lines = 0;
    while let Ok(e) = ev_rx.try_recv() {
        match e {
            Event::FileChange { author, change } => changes.push((author, change)),
            Event::Tool { name, .. } if name == "wrote" => write_tool_lines += 1,
            _ => {}
        }
    }
    assert_eq!(changes.len(), 1);
    let (author, c) = &changes[0];
    assert_eq!((author.as_str(), c.path.as_str(), c.created, c.added, c.removed), ("worker", "calc.py", false, 1, 1));
    assert_eq!(write_tool_lines, 0, "the change replaces the plain tool line");
    assert_eq!(sandbox.files.lock().unwrap()["calc.py"], "a\nB\nc\n");
}
