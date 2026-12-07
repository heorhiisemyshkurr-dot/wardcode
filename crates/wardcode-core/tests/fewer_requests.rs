//! D-086 and D-087: the same work in fewer requests of the model.
//!
//! Measured on a real run (29 requests, 2723 s): a request costs about 94 s of waiting
//! whatever is in it — 34 s at best, 209 s at worst, for prompts of the same size. So
//! the only thing worth optimizing is the number of requests, and the three places they
//! were burned for nothing are what these tests hold down.
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};
use wardcode_core::verify::WorkChange;
use wardcode_core::{Limits, Report, RoleModels, Team, TeamConfig};
use wardcode_store::Store;

fn change(path: &str, before: Option<&str>) -> WorkChange {
    WorkChange { path: path.into(), before: before.map(String::from) }
}

/// A run whose project folder really exists on disk, so reading it needs no container.
async fn run_in(
    dir: &std::path::Path,
    llm: Arc<FakeLlm>,
    changes: Option<Vec<WorkChange>>,
    files: &[(&str, &str)],
) -> (Report, Arc<FakeSandbox>) {
    let sandbox = Arc::new(FakeSandbox::default());
    for (path, text) in files {
        sandbox.files.lock().unwrap().insert(path.to_string(), text.to_string());
    }
    let committer = Arc::new(FakeCommitter::default());
    *committer.changes.lock().unwrap() = changes;
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", &dir.to_string_lossy(), "standard").await.unwrap();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let report = Team::new(
        llm,
        Arc::new(FakeProvider { sandbox: sandbox.clone(), languages: Default::default() }),
        committer,
        store,
        project,
        TeamConfig { models: RoleModels::same("m"), limits: Limits { rate_limit_wait_secs: 0, max_turns: 8, ..Limits::default() } },
        ev_tx,
    )
    .run("calc", h_rx, s_rx)
    .await;
    (report, sandbox)
}

#[tokio::test]
async fn the_boss_can_read_the_project_before_it_plans() {
    // Live, on an existing project, the Boss's very first request was two refusals —
    // `list_files` and `read_file`, both "no plan yet: the Boss must call create_tasks
    // first" — 209 s of waiting for nothing, and then it planned without having seen the
    // code. The containers do need the plan (it chooses the language); reading does not.
    let dir = std::env::temp_dir().join(format!("ward-read-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("console.py"), "def main():\n    print(1)\n").unwrap();
    std::fs::write(dir.join("src/calc.py"), "def add(a, b):\n    return a + b\n").unwrap();

    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("list_files", json!({})), ("read_file", json!({"path": "console.py"}))]));
    llm.push("boss", tools(&[]));
    let (_r, _s) = run_in(&dir, llm.clone(), None, &[]).await;

    // The answers went back into the chat the next request carries.
    let asked = llm.requests.lock().unwrap().clone();
    let all = asked.iter().flat_map(|r| r.messages.iter()).filter_map(|m| m.content.as_deref()).collect::<Vec<_>>().join("\n");
    assert!(all.contains("console.py"), "the listing came back: {all}");
    assert!(all.contains("def main():"), "the file itself came back: {all}");
    assert!(!all.contains("no plan yet: the Boss"), "nothing was refused: {all}");

    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn the_reviewer_is_handed_the_change_instead_of_hunting_for_it() {
    // Live, on a four-line fix: Security spent four requests reading the project's four
    // files to find out what had changed, and the Boss read them again afterwards. A
    // third of the run went into looking for a diff the program already had.
    let dir = std::env::temp_dir().join(format!("ward-diff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let before = "def main():\n    print(1)\n";
    let after = "def main():\n    print(1)\n\n\nif __name__ == \"__main__\":\n    main()\n";

    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Fix", "description": "d"}]}))]));
    llm.push("boss", tools(&[]));
    llm.push(
        "worker",
        tools(&[
            ("set_test_command", json!({"command": "python -m pytest -q"})),
            ("set_run_command", json!({"command": "python console.py"})),
        ]),
    );
    llm.push("worker", tools(&[("submit_task", json!({"task_id": 1}))]));
    llm.push("security", text("Nothing found."));
    let (_r, _s) = run_in(
        &dir,
        llm.clone(),
        Some(vec![change("console.py", Some(before)), change("tests/test_console.py", None)]),
        &[("console.py", after), ("tests/test_console.py", "def test_main():\n    pass\n")],
    )
    .await;

    // Security's turn carried the diff, with the added lines in it and nothing else.
    let asked = llm.requests.lock().unwrap().clone();
    let security = asked
        .iter()
        .filter(|r| r.messages.iter().filter_map(|m| m.content.as_deref()).any(|t| t.contains("It is your turn (security)")))
        .flat_map(|r| r.messages.iter())
        .filter_map(|m| m.content.as_deref())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(security.contains("What task #1 changed"), "{security}");
    assert!(security.contains("+    6     main()"), "the added lines, with numbers: {security}");
    assert!(security.contains("tests/test_console.py new file"), "the new test file too: {security}");

    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn nobody_is_handed_a_diff_when_there_is_nothing_submitted() {
    // It travels with the turn only while a task waits to be judged: an extra screenful
    // in every request is tokens for nothing.
    let dir = std::env::temp_dir().join(format!("ward-nodiff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Fix", "description": "d"}]}))]));
    llm.push("boss", tools(&[]));
    llm.push("worker", tools(&[("set_test_command", json!({"command": "python -m pytest -q"}))]));
    llm.push("worker", text("Working on it."));
    let (_r, _s) = run_in(&dir, llm.clone(), Some(vec![change("console.py", None)]), &[("console.py", "x = 1\n")]).await;

    let asked = llm.requests.lock().unwrap().clone();
    let all = asked.iter().flat_map(|r| r.messages.iter()).filter_map(|m| m.content.as_deref()).collect::<Vec<_>>().join("\n");
    assert!(!all.contains("changed since the last commit"), "{all}");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_change_reads_as_a_diff_with_line_numbers() {
    use wardcode_core::filediff::{as_text, file_change};
    let t = as_text(&file_change("calc.py", Some("def add(a, b):\n    return a - b\n"), "def add(a, b):\n    return a + b\n"));
    assert!(t.starts_with("=== calc.py +1 -1 ===\n"), "{t}");
    assert!(t.contains("-    2     return a - b\n"), "{t}");
    assert!(t.contains("+    2     return a + b\n"), "{t}");

    let made = as_text(&file_change("new.py", None, "x = 1\n"));
    assert!(made.starts_with("=== new.py new file, +1 -0 ===\n"), "{made}");
}

#[tokio::test]
async fn an_edit_hands_the_file_back_as_it_now_reads() {
    // D-087. Live run 22: the Worker edited console.py and then, two steps later, read it
    // back — the edit's result said only "edited console.py (34 lines now)", and the full
    // read it had from before the edit showed text the file no longer had. A request is
    // ~90 s of waiting, whatever is in it.
    let dir = std::env::temp_dir().join(format!("ward-edit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let before = "def main():
    print(1)
";

    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Fix", "description": "d"}]}))]));
    llm.push("boss", tools(&[]));
    llm.push(
        "worker",
        tools(&[(
            "edit_file",
            json!({"path": "console.py", "old_text": "    print(1)", "new_text": "    print(1)


if __name__ == \"__main__\":
    main()"}),
        )]),
    );
    llm.push("worker", text("Done."));
    let (_r, sandbox) = run_in(&dir, llm.clone(), None, &[("console.py", before)]).await;
    assert!(sandbox.files.lock().unwrap()["console.py"].contains("__main__"), "the edit landed");

    // The step after the edit was handed the whole file, with the new line in it.
    let asked = llm.requests.lock().unwrap().clone();
    let after_edit = asked
        .iter()
        .filter(|r| r.messages.iter().filter_map(|m| m.content.as_deref()).any(|c| c.starts_with("edited console.py")))
        .flat_map(|r| r.messages.iter())
        .filter_map(|m| m.content.as_deref())
        .collect::<Vec<_>>()
        .join("
");
    assert!(!after_edit.is_empty(), "the edit's result travelled to the next step");
    assert!(after_edit.contains("It now reads:"), "{after_edit}");
    assert!(after_edit.contains("if __name__ == \"__main__\":"), "the new text is in view: {after_edit}");
    assert!(after_edit.contains("def main():"), "and the rest of the file: {after_edit}");

    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn the_file_an_agent_changed_travels_with_its_next_turn() {
    // D-087, the other half: a turn is built from the chat alone, so across a turn
    // boundary nothing remembers what a file now says. In run 22 that cost the Worker
    // another request, reading back test_console.py it had written in the turn before.
    let dir = std::env::temp_dir().join(format!("ward-carry-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Fix", "description": "d"}]}))]));
    llm.push("boss", tools(&[]));
    // Turn one: write the test, then end the turn with a plain message.
    llm.push("worker", tools(&[("write_file", json!({"path": "test_console.py", "content": "def test_starts():
    assert run_it() == 0
"}))]));
    llm.push("worker", text("The failing test is in."));
    // The Boss answers, which hands the turn back to the Worker (pending task).
    llm.push("boss", text("Good, now fix it."));
    llm.push("worker", text("On it."));
    let (_r, _s) = run_in(&dir, llm.clone(), None, &[]).await;

    let asked = llm.requests.lock().unwrap().clone();
    let worker_turns: Vec<String> = asked
        .iter()
        .filter(|r| r.messages.iter().filter_map(|m| m.content.as_deref()).any(|c| c.contains("It is your turn (worker)")))
        .map(|r| r.messages.iter().filter_map(|m| m.content.as_deref()).collect::<Vec<_>>().join("
"))
        .collect();
    let carried: Vec<&String> =
        worker_turns.iter().filter(|t| t.contains("The files you changed, as they now read")).collect();
    assert_eq!(carried.len(), 1, "exactly one turn was handed the file back, not every turn: {worker_turns:#?}");
    assert!(carried[0].contains("assert run_it() == 0"), "the file's own text, not a diff: {}", carried[0]);
    // And only once: handed back, it does not ride along in every request afterwards.
    let boss_turns = asked
        .iter()
        .filter(|r| r.messages.iter().filter_map(|m| m.content.as_deref()).any(|c| c.contains("It is your turn (boss)")))
        .flat_map(|r| r.messages.iter())
        .filter_map(|m| m.content.as_deref())
        .collect::<Vec<_>>()
        .join("
");
    assert!(!boss_turns.contains("The files you changed"), "nobody else is handed them: {boss_turns}");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_read_from_before_a_change_is_not_kept_whole() {
    // The newest view of a file stays whole (live run 6). After an edit, the newest view
    // is the edit's own result: keeping the stale read as well would pay twice for the
    // file and show the model text it no longer has.
    use wardcode_llm::{ChatMessage, ToolCall};
    let old_body = "line one
".repeat(60);
    let new_body = "line two
".repeat(60);
    let call = |id: &str, name: &str| ToolCall { id: id.into(), name: name.into(), arguments: json!({"path": "calc.py"}) };
    let mut messages = vec![
        ChatMessage::user("go"),
        ChatMessage::assistant(None, vec![call("r1", "read_file")]),
        ChatMessage::tool_result("r1", old_body.clone()),
        ChatMessage::assistant(None, vec![call("e1", "edit_file")]),
        ChatMessage::tool_result("e1", format!("edited calc.py (60 lines now). It now reads:
{new_body}")),
        ChatMessage::assistant(None, vec![call("x1", "run_command")]),
        ChatMessage::tool_result("x1", "ok"),
    ];
    wardcode_core::shrink_old_results(&mut messages);
    let read_back = messages[2].content.clone().unwrap();
    assert!(read_back.chars().count() <= wardcode_core::OLD_RESULT_LIMIT + 40, "the stale read was cut: {read_back}");
    assert!(messages[4].content.as_deref().unwrap().contains(&new_body), "the change stayed whole");
}

#[tokio::test]
async fn a_long_file_comes_back_whole_lines_not_with_a_hole_in_it() {
    // Tool results other than a read are cut in the middle, which on a file would leave
    // text that looks like the file and is not. An edit's result is cut by lines, like a
    // read, with a note saying where to read on.
    let dir = std::env::temp_dir().join(format!("ward-long-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let body: String = (1..=2000).map(|i| format!("row_{i} = {i}
")).collect();

    let llm = Arc::new(FakeLlm::default());
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "Fix", "description": "d"}]}))]));
    llm.push("boss", tools(&[]));
    llm.push("worker", tools(&[("edit_file", json!({"path": "big.py", "old_text": "row_1 = 1", "new_text": "row_1 = 111"}))]));
    llm.push("worker", text("Done."));
    let (_r, _s) = run_in(&dir, llm.clone(), None, &[("big.py", body.as_str())]).await;

    let asked = llm.requests.lock().unwrap().clone();
    let result = asked
        .iter()
        .flat_map(|r| r.messages.iter())
        .filter_map(|m| m.content.as_deref())
        .find(|c| c.starts_with("edited big.py"))
        .expect("the edit's result was in a later request")
        .to_string();
    assert!(!result.contains("characters left out"), "no hole in the middle: {}", &result[..200]);
    assert!(result.contains("row_1 = 111"), "the change itself");
    assert!(result.contains("Read on with read_file from_line="), "and where to read the rest: {}", &result[..200]);

    std::fs::remove_dir_all(&dir).ok();
}
