//! Every main screen of the TUI, drawn by the real view code with sample data.
//! `cargo run -q -p wardcode-cli --example preview -- [width] [--color]`
//! Used for design reviews: what is printed here is what people see.
use wardcode_cli::live::{Live, live_panel};
use wardcode_cli::view::*;
use wardcode_core::filediff::file_change;
use wardcode_core::{Event, Report, RoleModels, Status, StopReason, TaskSummary};

fn title(t: &str) {
    println!("\n=== {t}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let width: u16 = args.iter().find_map(|a| a.parse().ok()).unwrap_or(80);
    let color = args.iter().any(|a| a == "--color");
    let st = Style { color, width };
    let models = RoleModels {
        boss: "groq:openai/gpt-oss-120b".into(),
        worker: "groq:openai/gpt-oss-20b".into(),
        security: "groq:openai/gpt-oss-120b".into(),
    };
    let status = Status { round: 1, max_rounds: 10, cost: 0.0, budget: 5.0, turn: 12, max_turns: 200, requests: 23, tokens: 61_000 };

    title("BANNER");
    let info = BannerInfo { version: "0.1.0".into(), models: models.clone(), dir: "C:\\Users\\me\\wardcode-projects".into(), mode: "Standard".into() };
    println!("{}", banner(&info, st, 0));

    title("CHAT");
    let chat = [
        Event::Chat { author: "human".into(), text: "Make a CLI calculator".into() },
        Event::Chat { author: "boss".into(), text: "Plan: 3 tasks. Worker, start with #1.".into() },
        Event::Tool { author: "boss".into(), name: "planned".into(), detail: "3 tasks · python".into() },
        Event::FileChange { author: "worker".into(), change: file_change("calc.py", Some("def add(a, b):\n    return a - b\n"), "def add(a, b):\n    return a + b\n\ndef sub(a, b):\n    return a - b\n") },
        Event::Tool { author: "worker".into(), name: "ran".into(), detail: "$ pytest -q → exit 1".into() },
        {
            let (name, detail) = wardcode_core::display::stored_tool_view(r#"accept_task({"task_id":1}) ⇒ ERROR: cannot accept: tests failed (exit code 1)"#);
            Event::Tool { author: "boss".into(), name, detail }
        },
        Event::Note("nudged the Boss: 3 turns without any action".into()),
        Event::Notice("Worker removed most of calc.py (120 → 4 lines). /rewind can bring it back.".into()),
        Event::Waiting { seconds: 3, reason: "per-minute limit".into() },
    ];
    for e in &chat {
        println!("{}", format_event(e, st));
    }

    title("LIVE CREW (running)");
    let mut l = Live::default();
    l.start();
    let feed = [
        (0, Event::Context { rules: true, notes: 3, skills: 2 }),
        (100, Event::TurnStarted { role: "boss".into(), task: None }),
        (2_000, Event::TaskUpdate { id: 1, title: "Calculator logic".into(), status: "pending".into(), hard: true }),
        (2_000, Event::TaskUpdate { id: 2, title: "CLI".into(), status: "pending".into(), hard: false }),
        (5_000, Event::TurnStarted { role: "worker".into(), task: Some(1) }),
        (9_000, Event::FileChange { author: "worker".into(), change: file_change("calc.py", None, "a\nb\n") }),
        (12_000, Event::Tool { author: "worker".into(), name: "ran".into(), detail: "$ pytest -q → exit 0".into() }),
        (12_500, Event::TaskSpend { id: 1, requests: 7 }),
        (13_000, Event::Waiting { seconds: 20, reason: "per-minute limit".into() }),
    ];
    for (ms, e) in &feed {
        l.on_event(e, *ms);
    }
    for line in live_panel(&l, 15_000, width, 0, color) {
        println!("{line}");
    }

    title("ERROR / OK / WARN / INFO");
    println!("{}", error_block("E-KEY", "no API key yet", Some("the agents need a key"), Some("type /connect"), width, color));
    println!("{}", ok_line("Saved groq key", width, color));
    println!("{}", warn_line("Docker is not running", width, color));
    println!("{}", info_line("Opened the browser", width, color));

    title("INPUT (ready, typing, busy)");
    for (buffer, focus) in [("", Focus::Ready), ("/mo", Focus::Typing), ("", Focus::Busy)] {
        let v = InputView { buffer, hint: "What should the team build?", title: "message", help: DEFAULT_HELP, cursor: Some(true), at: None, focus };
        println!("{}", input_panel(&v, width, color));
    }
    for h in command_hints("/mo", width, color) {
        println!("{h}");
    }

    title("STATUS BAR (working)");
    let agents = [AgentState::Waiting, AgentState::Working, AgentState::Waiting];
    let bar = Bar { mood: Mood::Work, tick: 0, label: "Worker is working…", model: &short_models("groq:openai/gpt-oss-120b", Some("groq:openai/gpt-oss-20b")), mode: "Standard", agents, key: true, docker: true, status: Some(&status) };
    for line in status_bar(&bar, width, color) {
        println!("{line}");
    }

    title("MENU /model");
    let items = [
        model_item("openrouter/free", "Auto (free)", None, true, true),
        model_item("z-ai/glm-4.5-air:free", "GLM 4.5 Air (free)", Some(131_072), false, false),
        model_item("qwen/qwen3-coder:free", "Qwen3 Coder (free)", Some(262_144), false, false),
    ];
    let m = Menu { title: "model · all agents", context: Some(("current", "openrouter/free".into())), items: &items, selected: 1 };
    println!("{}", menu(&m, width, color));

    title("HELP");
    println!("{}", help_text(st));

    title("AGENTS");
    println!("{}", agents_text(&models, agents, st));

    title("REPORT");
    let report = Report {
        project: "calc".into(),
        reason: StopReason::Stuck { task_id: 2, reason: "the same failure 5 times".into() },
        tasks: vec![
            TaskSummary { id: 1, title: "Calculator logic".into(), status: "accepted".into(), rounds: 1 },
            TaskSummary { id: 2, title: "CLI".into(), status: "in_progress".into(), rounds: 3 },
        ],
        open_findings: vec![(3, "Scanner: possible Groq API key in cli.py:4".into())],
        requests: 41,
        tokens: 182_000,
        cost: 0.0,
        time: wardcode_core::Spent { model_secs: 4_680, tool_secs: 720, wait_secs: 1_222, total_secs: 5_948 },
    };
    println!("{}", report_box(&report, st));
}
