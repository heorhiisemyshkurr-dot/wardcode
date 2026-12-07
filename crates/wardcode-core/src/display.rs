//! How a tool call reads in the chat: a verb and a short summary instead of raw JSON.

use serde_json::Value;

fn short(s: &str, max: usize) -> String {
    let one_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= max {
        one_line
    } else {
        format!("{}…", one_line.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

/// `(verb, summary)` for a tool call and its result, e.g. ("wrote", "calc.py · 42 lines").
/// A failed call's summary starts with "✗ ".
pub fn tool_view(name: &str, args: &Value, result: &str) -> (String, String) {
    let s = |k: &str| args[k].as_str().unwrap_or_default().to_string();
    let id = |k: &str| match &args[k] {
        Value::Number(n) => format!("#{n}"),
        Value::String(t) => format!("#{}", t.trim_start_matches('#')),
        _ => String::new(),
    };
    let verb = match name {
        "write_file" => "wrote",
        "edit_file" => "edited",
        "read_file" => "read",
        "list_files" => "listed the files",
        "run_command" => "ran",
        "create_tasks" => "planned",
        "set_test_command" => "set the test command",
        "set_run_command" => "set the run command",
        "approve_test_command" => "approved the test command",
        "submit_task" => "submitted",
        "accept_task" => "accepted",
        "reject_task" => "returned",
        "report_finding" => "reported",
        "close_finding" => "closed finding",
        "remember" => "remembered",
        "unlock_tests" => "unlocked tests",
        "look" => "looked at the app",
        "use_skill" => "read skill",
        "ask_customer" => "asked the customer",
        "web_search" => "searched the web",
        "fetch_page" => "read the page",
        "delegate" => "sent a helper",
        "start_background" => "started in the background",
        "background_output" => "checked the background command",
        "stop_background" => "stopped the background command",
        "find_skills" => "looked for skills",
        "install_skill" => "installed skill",
        other => other,
    }
    .to_string();
    if let Some(err) = result.strip_prefix("ERROR:") {
        let tried = match name {
            "accept_task" => Some(("tried to accept", id("task_id"))),
            "submit_task" => Some(("tried to submit", id("task_id"))),
            "reject_task" => Some(("tried to return", id("task_id"))),
            "write_file" => Some(("tried to write", s("path"))),
            "edit_file" => Some(("tried to edit", s("path"))),
            "read_file" => Some(("tried to read", s("path"))),
            "create_tasks" => Some(("tried to plan", String::new())),
            "approve_test_command" => Some(("tried to approve the test command", String::new())),
            "set_test_command" => Some(("tried to set the test command", String::new())),
            "set_run_command" => Some(("tried to set the run command", String::new())),
            "unlock_tests" => Some(("tried to unlock tests", String::new())),
            "close_finding" => Some(("tried to close finding", id("finding_id"))),
            _ => None,
        };
        // "cannot accept: tests failed" → "tests failed": the verb already says it.
        let err = err.trim();
        let err = match err.split_once(": ") {
            Some((head, rest)) if head.starts_with("cannot ") && head.split(' ').count() <= 3 => rest,
            _ => err,
        };
        return match tried {
            Some((verb, target)) if !target.is_empty() => (verb.into(), format!("{target} ✗ {}", short(err, 160))),
            Some((verb, _)) => (verb.into(), format!("✗ {}", short(err, 160))),
            None => (verb, format!("✗ {}", short(err, 160))),
        };
    }
    let summary = match name {
        "write_file" => format!("{} · {} lines", s("path"), s("content").lines().count()),
        "read_file" | "edit_file" => s("path"),
        "delegate" => short(&s("task"), 80),
        "start_background" => short(&s("command"), 80),
        "background_output" | "stop_background" => id("id"),
        "list_files" | "approve_test_command" => String::new(),
        "run_command" => {
            let code = result
                .strip_prefix("exit code: ")
                .and_then(|r| r.split(|c: char| !c.is_ascii_digit() && c != '-').next())
                .unwrap_or("?");
            let timed_out = if result.lines().next().unwrap_or("").contains("timed out") { ", timed out" } else { "" };
            format!("$ {} → exit {code}{timed_out}", short(&s("command"), 100))
        }
        "create_tasks" => {
            let n = args["tasks"].as_array().map_or(0, Vec::len);
            format!("{n} task{} · {}", if n == 1 { "" } else { "s" }, s("language"))
        }
        "set_test_command" | "set_run_command" => short(&s("command"), 100),
        "submit_task" | "accept_task" => format!("task {}", id("task_id")),
        "reject_task" => format!("task {}: {}", id("task_id"), short(&s("reason"), 120)),
        "report_finding" => short(&s("title"), 120),
        "ask_customer" => short(&s("question"), 120),
        "web_search" => {
            let n = result.lines().filter(|l| l.starts_with(|c: char| c.is_ascii_digit()) && l.contains(". ")).count();
            format!("{} · {n} result{}", short(&s("query"), 100), if n == 1 { "" } else { "s" })
        }
        "fetch_page" => {
            let part = args["part"].as_u64().filter(|p| *p > 1).map(|p| format!(" · part {p}")).unwrap_or_default();
            format!("{}{part}", short(&s("url"), 100))
        }
        "close_finding" => id("finding_id"),
        "find_skills" => short(&s("query"), 100),
        "install_skill" => {
            let repo = s("repo");
            if repo.is_empty() { s("name") } else { format!("{} · {repo}", s("name")) }
        }
        "look" => {
            let what = if s("open").is_empty() { short(&s("command"), 60) } else { s("open") };
            let n = args["actions"].as_array().map_or(0, Vec::len);
            let acts = if n == 0 { String::new() } else { format!(" · {n} action{}", if n == 1 { "" } else { "s" }) };
            let saved = result.lines().find_map(|l| l.strip_prefix("Saved: ")).unwrap_or("");
            format!("{what}{acts}{}", if saved.is_empty() { String::new() } else { format!(" · {saved}") })
        }
        "remember" => format!("[{}] {}", s("kind"), short(&s("text"), 120)),
        "use_skill" => {
            let file = s("file");
            if file.is_empty() { s("name") } else { format!("{} · {file}", s("name")) }
        }
        _ => short(&args.to_string(), 120),
    };
    (verb, summary)
}

/// [`tool_view`] for a tool call stored in the chat history as `name(args) ⇒ result`
/// (`/logs`). Arguments cut short in storage are not valid JSON: then only the verb
/// and the result are known.
pub fn stored_tool_view(content: &str) -> (String, String) {
    let (name, rest) = content.split_once('(').unwrap_or((content, ""));
    let (args, result) = rest.rsplit_once(") ⇒ ").unwrap_or((rest.trim_end_matches(')'), ""));
    let args: Value = serde_json::from_str(args).unwrap_or(Value::Null);
    tool_view(name, &args, result)
}
