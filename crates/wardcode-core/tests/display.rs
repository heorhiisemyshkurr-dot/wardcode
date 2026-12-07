//! Tool calls as the chat shows them: a verb and a short summary, no raw JSON.
use wardcode_core::display::{stored_tool_view, tool_view};
use serde_json::json;

fn view(name: &str, args: serde_json::Value, result: &str) -> (String, String) {
    tool_view(name, &args, result)
}

#[test]
fn common_tools_read_like_sentences() {
    let code = "def add(a, b):\n    return a + b\n";
    assert_eq!(view("write_file", json!({"path": "calc.py", "content": code}), "wrote calc.py (31 bytes)"), ("wrote".into(), "calc.py · 2 lines".into()));
    assert_eq!(view("read_file", json!({"path": "calc.py"}), "…"), ("read".into(), "calc.py".into()));
    assert_eq!(
        view("run_command", json!({"command": "pytest -q"}), "exit code: 1\nstdout:\n1 failed\nstderr:\n"),
        ("ran".into(), "$ pytest -q → exit 1".into())
    );
    assert_eq!(
        view("run_command", json!({"command": "sleep 999"}), "exit code: -1 (timed out)\nstdout:\n"),
        ("ran".into(), "$ sleep 999 → exit -1, timed out".into())
    );
    assert_eq!(
        view("create_tasks", json!({"language": "python", "tasks": [{"title": "a"}, {"title": "b"}]}), "Plan created"),
        ("planned".into(), "2 tasks · python".into())
    );
    assert_eq!(view("submit_task", json!({"task_id": 3}), "ok"), ("submitted".into(), "task #3".into()));
    assert_eq!(view("reject_task", json!({"task_id": "#3", "reason": "no tests"}), "ok"), ("returned".into(), "task #3: no tests".into()));
    assert_eq!(view("remember", json!({"kind": "decision", "text": "ValueError on /0"}), "saved"), ("remembered".into(), "[decision] ValueError on /0".into()));
    assert_eq!(view("approve_test_command", json!({}), "approved"), ("approved the test command".into(), String::new()));
}

#[test]
fn errors_are_marked_and_long_text_is_shortened() {
    let (verb, s) = view("accept_task", json!({"task_id": 1}), "ERROR: tests failed (exit code 1): boom");
    assert_eq!(verb, "tried to accept", "a refused call never reads as done");
    assert_eq!(s, "#1 ✗ tests failed (exit code 1): boom");
    let (verb, s) = view("accept_task", json!({"task_id": 2}), "ERROR: cannot accept: tests failed (exit code 1)");
    assert_eq!((verb.as_str(), s.as_str()), ("tried to accept", "#2 ✗ tests failed (exit code 1)"));
    let (verb, s) = view("approve_test_command", json!({}), "ERROR: the Worker has not set a test command yet");
    assert_eq!((verb.as_str(), s.as_str()), ("tried to approve the test command", "✗ the Worker has not set a test command yet"));
    let (verb, s) = view("run_command", json!({"command": "x"}), "ERROR: sandbox is down");
    assert_eq!((verb.as_str(), s.as_str()), ("ran", "✗ sandbox is down"));
    let (_, s) = view("set_test_command", json!({"command": "x ".repeat(200)}), "ok");
    assert!(s.chars().count() <= 100 && s.ends_with('…'));
}

#[test]
fn stored_calls_are_shown_the_same_way() {
    assert_eq!(stored_tool_view("read_file({\"path\":\"a.py\"}) ⇒ print(1)"), ("read".into(), "a.py".into()));
    // Arguments cut short in storage: the verb is still known.
    assert_eq!(stored_tool_view("write_file({\"path\":\"a.py\",\"content\":\"…) ⇒ wrote a.py").0, "wrote");
}
