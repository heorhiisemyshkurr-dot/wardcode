//! How much text each model request carries (D-033): long outputs and long chats
//! must not blow up the context.
#[allow(dead_code)] // shared helpers; not every test file uses all of them
mod support;

use std::sync::Arc;

use wardcode_core::{
    AGENT_HISTORY, DIGEST_LIMIT, ENTRY_LIMIT, Limits, OLD_RESULT_LIMIT, RoleModels, StopReason, TOOL_RESULT_LIMIT, Team, TeamConfig,
    cut_middle, shrink_old_results,
};
use wardcode_llm::{ChatMessage, ChatRequest, Role as LlmRole};
use wardcode_store::Store;
use serde_json::json;
use support::*;
use tokio::sync::{mpsc, watch};

fn size(r: &ChatRequest) -> usize {
    r.messages.iter().map(|m| m.content.as_deref().map_or(0, |c| c.chars().count())).sum()
}

#[test]
fn long_output_keeps_its_start_and_end() {
    let text = format!("START{}END: error here", "x".repeat(50_000));
    let c = cut_middle(&text, 4_000);
    assert!(c.starts_with("START") && c.ends_with("END: error here"));
    assert!(c.chars().count() < 4_100);
    assert!(c.contains("characters left out"));
    assert_eq!(cut_middle("short", 4_000), "short");
}

#[test]
fn only_the_newest_tool_results_stay_whole() {
    let mut m = vec![ChatMessage::system("s")];
    for i in 0..4 {
        m.push(ChatMessage::tool_result(format!("c{i}"), format!("{i}{}", "y".repeat(3_000))));
    }
    shrink_old_results(&mut m);
    let sizes: Vec<usize> = m.iter().filter(|x| x.role == LlmRole::Tool).map(|x| x.content.as_ref().unwrap().chars().count()).collect();
    assert!(sizes[0] < OLD_RESULT_LIMIT + 60 && sizes[1] < OLD_RESULT_LIMIT + 60, "{sizes:?}");
    assert_eq!(sizes[2..], [3_001, 3_001], "the two newest are whole");
}

async fn team(llm: Arc<FakeLlm>, sandbox: Arc<FakeSandbox>, store: Store, project: String) -> Team {
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    Team::new(
        llm,
        Arc::new(FakeProvider { sandbox, languages: Default::default() }),
        Arc::new(FakeCommitter::default()),
        store,
        project,
        TeamConfig {
            models: RoleModels::same("m"),
            limits: Limits { rate_limit_wait_secs: 0, retry_waits_secs: vec![0, 0, 0], max_turns: 2, ..Limits::default() },
        },
        ev_tx,
    )
}

#[tokio::test]
async fn a_turn_with_huge_outputs_stays_small() {
    let llm = Arc::new(FakeLlm::default());
    let sandbox = Arc::new(FakeSandbox::default());
    // A 60 000-character file, read six times in one Worker turn.
    sandbox.files.lock().unwrap().insert("big.log".into(), "z".repeat(60_000));
    llm.push("boss", tools(&[("create_tasks", json!({"language": "python", "tasks": [{"title": "T", "description": "d"}]}))]));
    for _ in 0..6 {
        llm.push("worker", tools(&[("read_file", json!({"path": "big.log"}))]));
    }
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let r = team(llm.clone(), sandbox, store, project).await.run("x", h_rx, s_rx).await;
    assert_eq!(r.reason, StopReason::MaxTurns);
    let reqs = llm.requests.lock().unwrap();
    let worker: Vec<usize> =
        reqs.iter().filter(|r| r.messages[0].content.as_deref().unwrap_or("").contains("ROLE: WORKER")).map(size).collect();
    assert_eq!(worker.len(), 7, "seven model calls in the Worker turn");
    // Every role is told that [human] is the customer and not to speak for them.
    assert!(reqs.iter().all(|r| r.messages[0].content.as_deref().unwrap_or("").contains("never write as the customer")));
    // Two whole results at most, the rest shortened: about 10 000 characters, not 360 000.
    let budget = 2 * (TOOL_RESULT_LIMIT + 100) + 6 * (OLD_RESULT_LIMIT + 100) + 8_000;
    assert!(worker.iter().all(|s| *s < budget), "request sizes {worker:?} (budget {budget})");
}

#[tokio::test]
async fn a_long_chat_is_sent_as_a_short_window() {
    let llm = Arc::new(FakeLlm::default());
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    store.insert_task(&project, "T", "d").await.unwrap();
    for i in 0..60 {
        store.add_message(&project, "worker", "text", &format!("message {i} {}", "w".repeat(5_000))).await.unwrap();
    }
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    let t = team(llm.clone(), Arc::new(FakeSandbox::default()), store, project).await.restore().await.unwrap();
    t.run("go on", h_rx, s_rx).await;
    let reqs = llm.requests.lock().unwrap();
    let agent = &reqs[0];
    let chat = agent.messages[1].content.as_deref().unwrap();
    let budget = AGENT_HISTORY * (ENTRY_LIMIT + 20) + DIGEST_LIMIT + 400;
    assert!(chat.chars().count() < budget, "{}", chat.chars().count());
    assert!(!chat.contains("message 30 "), "older messages are not sent whole");
}

#[tokio::test]
async fn the_plan_is_not_created_twice() {
    let llm = Arc::new(FakeLlm::default());
    let plan = json!({"language": "python", "tasks": [{"title": "Setup project", "description": "d"}]});
    llm.push("boss", tools(&[("create_tasks", plan)]));
    // Seen live: a near-copy of the unfinished plan under other titles.
    let again = json!({"language": "python", "tasks": [{"title": "Set up the project", "description": "d"}]});
    llm.push("boss", tools(&[("create_tasks", again)]));
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    let (_h, h_rx) = mpsc::unbounded_channel();
    let (_s, s_rx) = watch::channel(false);
    team(llm.clone(), Arc::new(FakeSandbox::default()), store.clone(), project.clone()).await.run("x", h_rx, s_rx).await;
    assert_eq!(store.tasks(&project).await.unwrap().len(), 1, "the repeated plan was refused");
    let reqs = llm.requests.lock().unwrap();
    let refused = reqs.iter().any(|r| r.messages.iter().any(|m| m.content.as_deref().is_some_and(|c| c.contains("the plan still has unfinished tasks"))));
    assert!(refused, "the Boss is told why");
}

#[test]
fn the_wait_the_provider_asks_for_is_read() {
    use wardcode_core::retry_after_secs;
    assert_eq!(retry_after_secs("Rate limit reached for model `x`. Please try again in 2.5s. Need more tokens?"), Some(3));
    assert_eq!(retry_after_secs("Please try again in 870ms."), Some(1));
    assert_eq!(retry_after_secs("Please try again in 1m2.5s."), Some(63));
    assert_eq!(retry_after_secs("slow down"), None);
}

#[test]
fn the_newest_read_of_each_file_stays_whole() {
    use wardcode_llm::ToolCall;
    let read = |id: &str, path: &str| ChatMessage::assistant(None, vec![ToolCall { id: id.into(), name: "read_file".into(), arguments: json!({"path": path}) }]);
    let big = |n: char| n.to_string().repeat(3_000);
    let mut m = vec![
        ChatMessage::system("s"),
        read("1", "a.py"),
        ChatMessage::tool_result("1", big('1')),
        read("2", "b.py"),
        ChatMessage::tool_result("2", big('2')),
        read("3", "a.py"),
        ChatMessage::tool_result("3", big('3')),
        read("4", "c.py"),
        ChatMessage::tool_result("4", big('4')),
        read("5", "d.py"),
        ChatMessage::tool_result("5", big('5')),
    ];
    shrink_old_results(&mut m);
    let len = |i: usize| m[i].content.as_ref().unwrap().chars().count();
    assert!(len(2) < 400, "an older read of a.py is shortened");
    assert_eq!((len(4), len(6)), (3_000, 3_000), "the newest reads of b.py and a.py stay whole, though old");
}

#[test]
fn a_long_file_is_read_in_parts_never_with_a_hole() {
    use wardcode_core::read_window;
    let text: String = (1..=10).map(|i| format!("line {i}\n")).collect();
    assert_eq!(read_window(&text, None, None, 1000), text, "a short file comes whole, with no note");
    let part = read_window(&text, None, None, 30);
    assert!(part.starts_with("[lines 1-4 of 10. Read on with read_file from_line=5.]"), "{part}");
    assert!(part.contains("line 4\n") && !part.contains("line 5"));
    let rest = read_window(&text, Some(5), None, 1000);
    assert!(rest.starts_with("[lines 5-10 of 10.]") && rest.contains("line 10"), "{rest}");
    let one = read_window(&text, Some(3), Some(3), 1000);
    assert!(one.contains("line 3") && !one.contains("line 4"), "{one}");
    // A single line longer than the limit still comes (never an empty answer).
    assert!(read_window(&"x".repeat(50), None, None, 10).contains("xxxxx"));
}
