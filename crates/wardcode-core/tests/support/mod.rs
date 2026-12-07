//! Test doubles: a scripted model, an in-memory sandbox and a recording committer.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use wardcode_core::{Committer, SandboxProvider};
use wardcode_llm::{BoxFuture, ChatRequest, ChatResponse, LlmClient, LlmError, ToolCall};
use wardcode_sandbox::{ExecResult, Role, Sandbox, SandboxError, can_write, validate_rel_path};
use serde_json::Value;

/// Which conversation a request belongs to, read from the system prompt marker.
fn channel(req: &ChatRequest) -> String {
    let sys = req.messages.first().and_then(|m| m.content.clone()).unwrap_or_default();
    for c in ["BOSS", "WORKER", "SECURITY", "HELPER"] {
        if sys.contains(&format!("ROLE: {c}")) {
            return c.to_lowercase();
        }
    }
    "unknown".into()
}

#[derive(Default)]
pub struct FakeLlm {
    queues: Mutex<HashMap<String, VecDeque<Result<ChatResponse, LlmError>>>>,
    pub requests: Mutex<Vec<ChatRequest>>,
    /// Channels whose requests never answer (a model that hangs).
    pub hanging: Mutex<Vec<String>>,
    /// Channels that answer at first and then go quiet, from the given call onwards
    /// (1 = the first call). This is how a real model failed: it answered, then stopped.
    pub hang_from: Mutex<HashMap<String, usize>>,
    /// How many calls each channel has had.
    pub calls: Mutex<HashMap<String, usize>>,
    /// Providers there is a key for. Empty means "not known", and then the team is
    /// free to move to any model, which is what most tests want.
    pub providers: Mutex<Vec<&'static str>>,
}

pub fn text(t: &str) -> ChatResponse {
    ChatResponse { content: Some(t.into()), tool_calls: vec![], cost: 0.0, tokens: 10 }
}

pub fn tools(calls: &[(&str, Value)]) -> ChatResponse {
    ChatResponse {
        content: None,
        tool_calls: calls
            .iter()
            .enumerate()
            .map(|(i, (n, a))| ToolCall { id: format!("c{i}"), name: n.to_string(), arguments: a.clone() })
            .collect(),
        cost: 0.0,
        tokens: 10,
    }
}

impl FakeLlm {
    pub fn push(&self, channel: &str, r: ChatResponse) {
        self.queues.lock().unwrap().entry(channel.into()).or_default().push_back(Ok(r));
    }
    pub fn push_err(&self, channel: &str, e: LlmError) {
        self.queues.lock().unwrap().entry(channel.into()).or_default().push_back(Err(e));
    }
}

impl LlmClient for FakeLlm {
    fn providers(&self) -> Vec<&'static str> {
        self.providers.lock().unwrap().clone()
    }

    fn chat(&self, req: ChatRequest) -> BoxFuture<'_, Result<ChatResponse, LlmError>> {
        let ch = channel(&req);
        self.requests.lock().unwrap().push(req);
        let next = self.queues.lock().unwrap().get_mut(&ch).and_then(|q| q.pop_front());
        let n = {
            let mut calls = self.calls.lock().unwrap();
            let e = calls.entry(ch.clone()).or_insert(0);
            *e += 1;
            *e
        };
        let hang = self.hanging.lock().unwrap().contains(&ch)
            || self.hang_from.lock().unwrap().get(&ch).is_some_and(|&from| n >= from);
        Box::pin(async move {
            if hang {
                std::future::pending::<()>().await;
            }
            next.unwrap_or_else(|| Ok(text("…")))
        })
    }
}

#[derive(Default)]
pub struct FakeSandbox {
    pub files: Mutex<HashMap<String, String>>,
    pub failing_commands: Mutex<HashSet<String>>,
    /// Commands containing any of these fail (for long generated scripts).
    pub fail_containing: Mutex<Vec<String>>,
    pub commands: Mutex<Vec<(Role, String)>>,
    /// What `look` returns; `None` = this sandbox has no screen.
    pub screenshot: Mutex<Option<wardcode_sandbox::screen::Screenshot>>,
    /// How long each file read takes (to see reads run at the same time).
    pub read_delay_ms: Mutex<u64>,
    /// Commands that succeed and print nothing at all — a program with no entry point
    /// behaves exactly like this: exit 0, not one byte of output.
    pub silent_containing: Mutex<Vec<String>>,
    /// How many times the containers were stopped (D-089).
    pub stops: Mutex<usize>,
}

impl Sandbox for FakeSandbox {
    fn exec(&self, role: Role, command: &str) -> wardcode_sandbox::BoxFuture<'_, Result<ExecResult, SandboxError>> {
        self.commands.lock().unwrap().push((role, command.to_string()));
        let fail = self.failing_commands.lock().unwrap().contains(command)
            || self.fail_containing.lock().unwrap().iter().any(|s| command.contains(s.as_str()));
        // A without-code check script prints its mark before the tests run.
        let ready = command.contains("WARD-CHECK-READY");
        let silent = self.silent_containing.lock().unwrap().iter().any(|s| command.contains(s.as_str()));
        if silent {
            return Box::pin(async move {
                Ok(ExecResult { exit_code: 0, stdout: String::new(), stderr: String::new(), timed_out: false })
            });
        }
        Box::pin(async move {
            Ok(ExecResult {
                exit_code: if fail { 1 } else { 0 },
                stdout: if ready { "WARD-CHECK-READY
".into() } else if fail { String::new() } else { "ok".into() },
                stderr: if fail { "boom".into() } else { String::new() },
                timed_out: false,
            })
        })
    }
    fn read_file(&self, _role: Role, path: &str) -> wardcode_sandbox::BoxFuture<'_, Result<String, SandboxError>> {
        let r = validate_rel_path(path).and_then(|p| {
            self.files.lock().unwrap().get(&p).cloned().ok_or(SandboxError::Docker(format!("no such file: {p}")))
        });
        let delay = *self.read_delay_ms.lock().unwrap();
        Box::pin(async move {
            if delay > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            }
            r
        })
    }
    fn write_file(&self, role: Role, path: &str, content: &str) -> wardcode_sandbox::BoxFuture<'_, Result<(), SandboxError>> {
        let r = validate_rel_path(path).and_then(|p| {
            if !can_write(role, &p) {
                return Err(SandboxError::Forbidden { role: role.id(), path: p });
            }
            self.files.lock().unwrap().insert(p, content.to_string());
            Ok(())
        });
        Box::pin(async move { r })
    }
    fn look(&self, _req: &wardcode_sandbox::screen::LookRequest) -> wardcode_sandbox::BoxFuture<'_, Result<wardcode_sandbox::screen::Screenshot, SandboxError>> {
        let r = self.screenshot.lock().unwrap().clone().ok_or(SandboxError::Docker("no screen".into()));
        Box::pin(async move { r })
    }
    fn list_files(&self, _role: Role) -> wardcode_sandbox::BoxFuture<'_, Result<Vec<String>, SandboxError>> {
        let mut v: Vec<String> = self.files.lock().unwrap().keys().cloned().collect();
        v.sort();
        Box::pin(async move { Ok(v) })
    }
    fn stop(&self) -> wardcode_sandbox::BoxFuture<'_, Result<(), SandboxError>> {
        *self.stops.lock().unwrap() += 1;
        Box::pin(async { Ok(()) })
    }
}

pub struct FakeProvider {
    pub sandbox: Arc<FakeSandbox>,
    pub languages: Mutex<Vec<String>>,
}

impl SandboxProvider for FakeProvider {
    fn start(&self, language: &str) -> BoxFuture<'_, Result<Arc<dyn Sandbox>, String>> {
        self.languages.lock().unwrap().push(language.to_string());
        let sb: Arc<dyn Sandbox> = self.sandbox.clone();
        Box::pin(async move { Ok(sb) })
    }
}

#[derive(Default)]
pub struct FakeCommitter {
    pub commits: Mutex<Vec<String>>,
    /// What `changes` reports; `None` = unknown (the without-code check is skipped).
    pub changes: Mutex<Option<Vec<wardcode_core::verify::WorkChange>>>,
    /// Names of the snapshots taken, in order.
    pub snapshots: Mutex<Vec<String>>,
}

impl Committer for FakeCommitter {
    fn commit(&self, summary: &str) -> BoxFuture<'_, Result<Option<String>, String>> {
        self.commits.lock().unwrap().push(summary.to_string());
        Box::pin(async move { Ok(Some("abc1234".to_string())) })
    }
    fn snapshot(&self, name: &str) -> BoxFuture<'_, Result<Option<String>, String>> {
        self.snapshots.lock().unwrap().push(name.to_string());
        Box::pin(async { Ok(Some("snap123".to_string())) })
    }
    fn restore_snapshot(&self, name: &str) -> BoxFuture<'_, Result<(), String>> {
        self.snapshots.lock().unwrap().push(format!("restored {name}"));
        Box::pin(async { Ok(()) })
    }
    fn changes(&self) -> BoxFuture<'_, Result<Option<Vec<wardcode_core::verify::WorkChange>>, String>> {
        let c = self.changes.lock().unwrap().clone();
        Box::pin(async move { Ok(c) })
    }
}
