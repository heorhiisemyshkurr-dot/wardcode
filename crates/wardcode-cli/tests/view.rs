use wardcode_cli::theme::{PRIMARY, paint};
use wardcode_cli::view::{BannerInfo, Style, banner, format_event, input_box, report_box, status_line};
use wardcode_core::{Event, Report, RoleModels, Status, StopReason};

const PLAIN: Style = Style { color: false, width: 80 };

fn chat(author: &str, text: &str) -> Event {
    Event::Chat { author: author.into(), text: text.into() }
}

fn info() -> BannerInfo {
    BannerInfo {
        version: "0.1.0".into(),
        models: RoleModels { boss: "m/boss".into(), worker: "m/worker".into(), security: "m/sec".into() },
        dir: "C:\\work\\hello".into(),
        mode: "Standard".into(),
    }
}

fn report() -> Report {
    Report {
        project: "p".into(),
        reason: StopReason::Completed,
        tasks: vec![],
        open_findings: vec![],
        requests: 2,
        tokens: 500,
        cost: 0.01,
        time: Default::default(),
    }
}

#[test]
fn chat_line_shows_english_name() {
    // Agents and the human: a blank line, their own mark and name on a line of their own,
    // then the text behind a bar. System is a quiet "·" line.
    assert_eq!(format_event(&chat("boss", "Plan is ready."), PLAIN), "\n◆ Boss\n│ Plan is ready.");
    assert_eq!(format_event(&chat("worker", "ok"), PLAIN), "\n● Worker\n│ ok");
    assert_eq!(format_event(&chat("security", "ok"), PLAIN), "\n■ Security\n│ ok");
    assert_eq!(format_event(&chat("human", "ok"), PLAIN), "\n▶ You\n│ ok");
    assert_eq!(format_event(&chat("system", "ok"), PLAIN), "· System    ok");
}

#[test]
fn multiline_text_is_indented_under_text() {
    assert_eq!(format_event(&chat("boss", "one\ntwo"), PLAIN), "\n◆ Boss\n│ one\n│ two");
}

#[test]
fn authors_differ_by_color_too() {
    use wardcode_cli::theme::{BOSS, SECURITY, USER, WORKER};
    use wardcode_cli::view::author_color;
    assert_eq!(author_color("boss"), BOSS);
    assert_eq!(author_color("human"), USER);
    assert_eq!(author_color("worker"), WORKER);
    assert_eq!(author_color("security"), SECURITY);
    let colors = [BOSS, USER, WORKER, SECURITY];
    for (i, a) in colors.iter().enumerate() {
        for b in &colors[i + 1..] {
            assert_ne!(a, b);
        }
    }
    let st = Style { color: true, width: 80 };
    let boss = format_event(&chat("boss", "x"), st);
    assert!(boss.contains("38;2;192;132;252m◆"), "the Boss is purple: {boss:?}");
    assert!(format_event(&chat("human", "x"), st).contains("38;2;34;211;238m▶"), "the user is cyan");
    assert!(format_event(&chat("worker", "x"), st).contains("38;2;74;222;128m●"), "the Worker is green");
}

#[test]
fn bold_and_code_in_a_message() {
    let out = format_event(&chat("boss", "**Question 1.** Where?\n```\n    indented\n```"), PLAIN);
    assert_eq!(out, "\n◆ Boss\n│ Question 1. Where?\n│ ```\n│     indented\n│ ```");
    let colored = format_event(&chat("boss", "a **b** c"), Style { color: true, width: 80 });
    assert!(colored.contains("\x1b[1m\x1b[38;2;228;228;231mb"), "bold in color: {colored:?}");
    assert!(!colored.contains("**"));
}

#[test]
fn a_long_message_wraps_behind_its_bar() {
    let text = "word ".repeat(40);
    let out = format_event(&chat("worker", &text), Style { color: false, width: 40 });
    let body: Vec<&str> = out.lines().skip(2).collect();
    assert!(body.len() > 3);
    assert!(body.iter().all(|l| l.starts_with("│ ") && l.chars().count() <= 40), "{out}");
}

#[test]
fn tool_line_is_nested() {
    // Who, what, and a short summary.
    let e = Event::Tool { author: "worker".into(), name: "wrote".into(), detail: "calc.py · 42 lines".into() };
    assert_eq!(format_event(&e, PLAIN), "  ⎿ Worker wrote calc.py · 42 lines");
}

#[test]
fn notice_is_marked() {
    assert_eq!(format_event(&Event::Notice("P-05".into()), PLAIN), "▲ P-05");
}

#[test]
fn status_event_prints_nothing() {
    let s = Status { round: 0, max_rounds: 10, cost: 0.0, budget: 5.0, turn: 1, max_turns: 200, requests: 1, tokens: 10 };
    assert_eq!(format_event(&Event::Status(s), PLAIN), "");
}

#[test]
fn status_line_format() {
    let s = Status { round: 2, max_rounds: 10, cost: 0.0123, budget: 5.0, turn: 14, max_turns: 200, requests: 20, tokens: 3400 };
    assert_eq!(status_line(&s, "Standard"), "round 2/10 · $0.0123 / $5.00 · turn 14/200 · Standard");
}

#[test]
fn banner_has_logo_and_info() {
    let b = banner(&info(), PLAIN, 0);
    assert!(b.contains(wardcode_cli::view::LOGO[0]));
    assert!(b.contains("three agents · one project"));
    assert!(b.contains("C:\\work\\hello"));
    assert!(b.contains("Standard"));
    assert!(b.contains("m/worker"));
    assert!(b.contains("v0.1.0"));
}

#[test]
fn the_logo_is_small_and_minimal() {
    use wardcode_cli::view::LOGO;
    let w = LOGO[0].chars().count();
    assert!(LOGO.iter().all(|l| l.chars().count() == w), "{LOGO:?}");
    assert!(LOGO.len() <= 5 && w <= 40, "{LOGO:?}");
    assert!(LOGO.iter().all(|l| l.chars().all(|c| c == '█' || c == ' ')), "only blocks: {LOGO:?}");
    let b = banner(&info(), Style { color: false, width: 44 }, 0);
    assert!(b.contains(LOGO[1]), "fits a 44-column window: {b}");
}

#[test]
fn very_narrow_banner_falls_back_to_text() {
    let b = banner(&info(), Style { color: false, width: 25 }, 0);
    assert!(!b.contains('█'));
    assert!(b.contains("WARDCODE"));
}

#[test]
fn cursor_blinks_about_twice_a_second() {
    use wardcode_cli::view::cursor_on;
    assert!(cursor_on(0));
    assert!(!cursor_on(6));
    assert!(cursor_on(12));
}

#[test]
fn input_box_cursor_keeps_its_cell_when_off() {
    use wardcode_cli::view::{CURSOR, input_box_cursor};
    for text in ["", "hello"] {
        let on = input_box_cursor(text, 40, false, "hint", Some(true));
        let off = input_box_cursor(text, 40, false, "hint", Some(false));
        let (on, off) = (on.lines().nth(1).unwrap(), off.lines().nth(1).unwrap());
        assert!(on.contains(CURSOR) && !off.contains(CURSOR));
        assert_eq!(on.chars().count(), 40);
        assert_eq!(off.chars().count(), 40, "the box must not jump when the cursor blinks");
    }
    let typed = input_box_cursor("hello", 40, false, "hint", Some(true));
    assert!(typed.contains(&format!("hello{CURSOR}")));
    let empty = input_box_cursor("", 40, false, "hint", Some(true));
    assert!(empty.contains(&format!("{CURSOR}hint")));
}

#[test]
fn input_box_shows_placeholder_when_empty() {
    let b = input_box("", 40, false);
    let lines: Vec<&str> = b.lines().collect();
    // Titled border, prompt, bottom border; the keys under the box, outside it.
    assert_eq!(lines.len(), 4);
    assert!(lines[0].starts_with("╭─ message ") && lines[0].ends_with('╮'));
    assert!(lines[1].starts_with("│  ❯ type a message, /stop to stop"), "{b}");
    assert!(lines[2].starts_with('╰'));
    assert!(lines[3].starts_with("  enter send") && !lines[3].contains('│'), "{b}");
    assert!(lines[..3].iter().all(|l| l.chars().count() == 40), "{b}");
}

#[test]
fn input_border_shows_focus() {
    use wardcode_cli::view::{Focus, InputView, input_panel};
    let draw = |focus| {
        let v = InputView { buffer: "", hint: "h", title: "message", help: "", cursor: None, at: None, focus };
        input_panel(&v, 40, true)
    };
    assert!(draw(Focus::Ready).contains("38;2;176;38;255"), "ready: purple border");
    assert!(draw(Focus::Typing).contains("38;2;224;64;251"), "typing: accent border");
    assert!(draw(Focus::Busy).contains("38;2;69;69;82"), "team working: quiet border");
}

#[test]
fn input_box_shows_the_end_of_long_text() {
    let long = format!("{}END", "a".repeat(100));
    let b = input_box(&long, 30, false);
    let mid = b.lines().nth(1).unwrap();
    assert!(mid.contains("END"));
    assert_eq!(mid.chars().count(), 30);
}

#[test]
fn report_box_is_framed() {
    let r = report_box(&report(), PLAIN);
    assert!(r.starts_with('╭'));
    assert!(r.contains("WardCode report"));
    assert!(r.trim_end().ends_with('╯'));
}

#[test]
fn plain_mode_has_no_escape_codes() {
    let all = [
        banner(&info(), PLAIN, 0),
        format_event(&chat("boss", "x"), PLAIN),
        input_box("", 40, false),
        report_box(&report(), PLAIN),
    ]
    .concat();
    assert!(!all.contains('\x1b'));
}

#[test]
fn color_mode_uses_truecolor() {
    assert!(paint("x", PRIMARY, true).contains("38;2;176;38;255"));
    assert_eq!(paint("x", PRIMARY, false), "x");
    let colored = format_event(&chat("boss", "x"), Style { color: true, width: 80 });
    assert!(colored.contains("38;2;192;132;252"));
}

#[test]
fn input_box_can_show_another_hint() {
    let b = wardcode_cli::view::input_box_hint("", 50, false, "What should the team build?");
    assert!(b.lines().nth(1).unwrap().contains("❯ What should the team build?"));
}

#[test]
fn banner_shows_the_mascot_next_to_the_crew_card() {
    use wardcode_cli::view::MASCOT;
    let b = banner(&info(), PLAIN, 0);
    let body = MASCOT[1];
    assert!(b.lines().any(|l| l.starts_with(body) && l.contains("Boss") && l.contains("m/boss · idle")), "{b}");
    assert!(b.contains("── crew"));
    assert!(!b.contains('│'), "the card is compact, without a box");
}

#[test]
fn long_paths_and_models_wrap_instead_of_being_cut() {
    let mut i = info();
    i.dir = format!("C:\\Users\\dev\\{}\\END", "very-long-folder-name\\".repeat(4));
    i.models.worker = format!("{}/END", "provider-x".repeat(6));
    let b = banner(&i, Style { color: false, width: 60 }, 0);
    assert!(!b.contains('…'), "{b}");
    assert!(b.contains("END"), "{b}");
    assert!(b.lines().all(|l| l.chars().count() <= 60), "{b}");
}

#[test]
fn the_logo_slides_in_glitters_and_slides_away_once() {
    use wardcode_cli::view::{LOGO, LOGO_HOLD, LOGO_IN, LOGO_OUT, LOGO_SHOWN, logo_columns};
    let w = LOGO[0].chars().count();
    // In: from nothing, the right end first, smoothly (each frame shows more).
    assert_eq!(logo_columns(0, w), 0);
    let going_in: Vec<usize> = (0..=LOGO_IN).map(|t| logo_columns(t, w)).collect();
    assert!(going_in.windows(2).all(|p| p[0] <= p[1]), "{going_in:?}");
    assert_eq!(logo_columns(LOGO_SHOWN, w), w);
    // Out: back the same way, then gone for good.
    let end = LOGO_IN + LOGO_HOLD + LOGO_OUT;
    let going_out: Vec<usize> = (LOGO_IN + LOGO_HOLD..=end).map(|t| logo_columns(t, w)).collect();
    assert!(going_out.windows(2).all(|p| p[0] >= p[1]), "{going_out:?}");
    assert_eq!(logo_columns(end, w), 0);
    assert_eq!(logo_columns(end + 1000, w), 0);

    let st = Style { color: true, width: 100 };
    let ink = |t: u32| banner(&info(), st, t).lines().take(LOGO.len()).map(|l| l.matches('█').count()).sum::<usize>();
    let full: usize = LOGO.iter().map(|l| l.matches('█').count()).sum();
    assert_eq!(ink(LOGO_SHOWN), full);
    // While it stands, the logo keeps its colours (only the rook glitters).
    let logo_rows = |t: u32| banner(&info(), st, t).lines().take(LOGO.len()).map(String::from).collect::<Vec<_>>();
    assert_eq!(logo_rows(LOGO_IN + 1), logo_rows(LOGO_IN + 20));
    assert!(ink(LOGO_IN / 2) > 0 && ink(LOGO_IN / 2) < full, "half way in");
    assert_eq!(ink(end + 5), 0, "gone after the show");
    assert_eq!(banner(&info(), st, 0).lines().count(), banner(&info(), st, end + 5).lines().count(), "frames keep the same height");
    // Without color (no animation) the logo simply stands.
    assert!(banner(&info(), Style { color: false, width: 100 }, end + 5).contains(LOGO[0]));
}

#[test]
fn wrap_keeps_every_character() {
    use wardcode_cli::view::wrap;
    let text = "one two three C:\\a\\very\\long\\path\\without\\spaces";
    let lines = wrap(text, 10);
    assert!(lines.iter().all(|l| l.chars().count() <= 10), "{lines:?}");
    assert_eq!(lines.concat().replace(' ', ""), text.replace(' ', ""));
}

#[test]
fn a_one_colour_rook_with_a_white_line_round_it_and_the_bar_has_eyes() {
    use wardcode_cli::view::{MASCOT, Mood, mascot_outline, mascot_row, mini_mascot};
    assert!(MASCOT.iter().all(|l| l.chars().count() == 9), "narrow: {MASCOT:?}");
    assert!(MASCOT.iter().all(|l| l.chars().rev().collect::<String>() == *l), "symmetric: {MASCOT:?}");
    assert_eq!(mascot_row(1, 4, false), MASCOT[1]);
    // The outline goes round the whole shape and leaves the inside out.
    let outline = mascot_outline();
    assert!(outline.contains(&(0, 0)) && outline.contains(&(4, 8)) && outline.contains(&(2, 1)), "{outline:?}");
    assert!(!outline.contains(&(2, 4)), "the middle is inside: {outline:?}");
    // Each next cell of the line is a neighbour of the last (a line, not jumps).
    for w in outline.windows(2) {
        let ((r1, c1), (r2, c2)) = (w[0], w[1]);
        assert!(r1.abs_diff(r2) <= 2 && c1.abs_diff(c2) <= 2, "jump {w:?} in {outline:?}");
    }
    let colors = |s: &str| s.split('\x1b').filter(|p| p.starts_with("[38")).map(|p| p.split('m').next().unwrap().to_string()).collect::<Vec<_>>();
    // One purple, shaded like a round tower: lit left of the middle, darker to the edges,
    // most on the right; the same shade down a column away from the line.
    use wardcode_cli::view::mascot_shade;
    let lum = |c: wardcode_cli::theme::Rgb| u32::from(c.0) + u32::from(c.1) + u32::from(c.2);
    let shades: Vec<u32> = (0..9).map(|c| lum(mascot_shade(c))).collect();
    let brightest = shades.iter().enumerate().max_by_key(|(_, l)| **l).unwrap().0;
    assert!((2..=4).contains(&brightest), "{shades:?}");
    assert!(shades[8] < shades[0] && shades[0] < shades[brightest], "{shades:?}");
    for c in 0..9 {
        let s = mascot_shade(c);
        assert!(s.2 > s.1 && s.0 > s.1, "still purple: {s:?}");
    }
    let frames: Vec<String> = (0..outline.len() as u32).map(|t| (0..5).map(|r| mascot_row(r, t, true)).collect()).collect();
    let all: std::collections::HashSet<String> = frames.iter().flat_map(|f| colors(f)).collect();
    assert!(all.contains("[38;2;255;255;255"), "the line's head is white: {all:?}");
    assert_eq!(colors(&mascot_row(2, 3, true))[3], colors(&mascot_row(3, 3, true))[3], "inside cells keep their column's shade");
    // The white head moves on every frame.
    assert_ne!(frames[0], frames[1]);
    let st = Style { color: true, width: 100 };
    assert_ne!(banner(&info(), st, 30), banner(&info(), st, 33), "the banner rook moves");
    // The eyes: open, a blink now and then, looking around at work, crossed on error.
    assert_eq!(mini_mascot(Mood::Idle, 5), "▐◕ ◕▌");
    assert_eq!(mini_mascot(Mood::Idle, 40), "▐- -▌");
    assert_ne!(mini_mascot(Mood::Work, 0), mini_mascot(Mood::Work, 3));
    assert_eq!(mini_mascot(Mood::Error, 0), "▐× ×▌");
}

#[test]
fn status_bar_is_structured_and_wraps_when_narrow() {
    use wardcode_cli::view::{AgentState, Bar, Mood, status_bar};
    let s = Status { round: 2, max_rounds: 10, cost: 0.0, budget: 5.0, turn: 14, max_turns: 200, requests: 20, tokens: 3400 };
    let bar = Bar {
        mood: Mood::Work,
        tick: 0,
        label: "Boss is working…",
        model: "openrouter/openrouter/free",
        mode: "Standard",
        agents: [AgentState::Working, AgentState::Waiting, AgentState::Waiting],
        key: true,
        docker: false,
        status: Some(&s),
    };
    let wide = status_bar(&bar, 300, false);
    // A thin rule above, apart from the input, then the bar itself.
    assert_eq!(wide.len(), 2);
    assert!(wide[0].trim().chars().all(|c| c == '─'), "{}", wide[0]);
    for part in ["openrouter/openrouter/free", "│ Standard │", "agents ◉○○", "api ✓", "docker ✗", "turn 14/200", "3.4k tok"] {
        assert!(wide[1].contains(part), "{part}: {}", wide[1]);
    }
    assert!(wide[1].contains(" │ "));
    let narrow = status_bar(&bar, 50, false);
    assert!(narrow.len() > 2);
    assert!(narrow.iter().all(|l| l.chars().count() <= 50), "{narrow:?}");
    assert!(narrow.concat().contains("openrouter/openrouter/free"), "nothing is cut");
}

#[test]
fn command_hints_show_matches_and_mark_the_tab_choice() {
    use wardcode_cli::view::command_hints;
    let h = command_hints("/re", 80, false);
    assert_eq!(h.len(), 3);
    assert!(h[0].contains("› /review"));
    assert!(h[1].contains("/rewind"));
    assert!(h[2].contains("/resume"));
    let all = command_hints("/", 80, false);
    assert!(all.last().unwrap().contains("more"), "long lists are shortened with a count");
}

#[test]
fn errors_have_a_code_a_reason_and_a_fix() {
    use wardcode_cli::view::error_block;
    let e = error_block("E-DOCKER", "Docker is not running", Some("agents run only in Docker"), Some("start Docker Desktop"), 60, false);
    let lines: Vec<&str> = e.lines().collect();
    assert_eq!(lines[0], "✗ E-DOCKER Docker is not running");
    assert!(lines[1].contains("why") && lines[1].contains("agents run only in Docker"));
    assert!(lines[2].contains("fix") && lines[2].contains("start Docker Desktop"));
}

#[test]
fn status_command_lists_agents_tasks_and_findings() {
    use wardcode_cli::view::{AgentState, StatusView, status_text};
    use wardcode_store::{StoredFinding, StoredTask};
    let tasks = vec![
        StoredTask { id: 1, title: "Parser".into(), description: String::new(), status: "accepted".into(), rounds: 0, hard: true, started_at: None, finished_at: None },
        StoredTask { id: 2, title: "CLI".into(), description: String::new(), status: "submitted".into(), rounds: 2, hard: false, started_at: None, finished_at: None },
    ];
    let findings = vec![StoredFinding { id: 7, title: "XSS".into(), details: String::new(), status: "open".into(), closed_note: None }];
    let models = info().models;
    let v = StatusView {
        name: "calc",
        path: "C:\\p\\calc",
        running: false,
        models: &models,
        agents: [AgentState::Done; 3],
        status: None,
        tasks: &tasks,
        findings: &findings,
        tick: 0,
    };
    let s = status_text(&v, PLAIN);
    for part in ["── status", "calc", "── tasks 1/2", "✓ #1 Parser", "◐ #2 CLI submitted · easy · 2 rounds", "── findings 1 open", "✗ #7 XSS", "m/sec · done"] {
        assert!(s.contains(part), "{part}\n{s}");
    }
}

#[test]
fn agents_command_explains_each_role() {
    use wardcode_cli::view::{AgentState, agents_text};
    let s = agents_text(&info().models, [AgentState::Idle; 3], PLAIN);
    assert!(s.contains("only security-reports/"));
    assert!(s.contains("m/worker"));
    assert!(s.contains("create_tasks"), "the Boss's tools are listed");
}

#[test]
fn logs_command_shows_the_last_entries() {
    use wardcode_cli::view::logs_text;
    use wardcode_store::StoredMessage;
    let msg = |id, author: &str, kind: &str, content: &str| StoredMessage { id, author: author.into(), kind: kind.into(), content: content.into() };
    let all = vec![
        msg(1, "human", "text", "build it"),
        msg(2, "boss", "text", "plan ready"),
        msg(3, "worker", "tool", "write_file({\"path\":\"a\"}) ⇒ wrote a"),
    ];
    let s = logs_text(&all, 2, PLAIN);
    assert!(s.contains("last 2 of 3"));
    assert!(!s.contains("build it"));
    assert!(s.contains("◆ Boss\n│ plan ready"), "{s}");
    assert!(s.contains("⎿ Worker wrote a · 0 lines"), "{s}");
}

#[test]
fn budget_command_sums_runs() {
    use wardcode_cli::view::budget_text;
    use wardcode_store::StoredRun;
    let runs = vec![
        StoredRun { id: 1, started_at: 0, requests: 10, tokens: 2000, cost: 0.5, stop_reason: Some("completed".into()) },
        StoredRun { id: 2, started_at: 0, requests: 5, tokens: 1500, cost: 0.25, stop_reason: None },
    ];
    let s = budget_text(&runs, None, 5.0, 120, PLAIN);
    assert!(s.contains("$5.00 per run"));
    assert!(s.contains("15 requests · 3.5k tokens · $0.7500"), "{s}");
    assert!(s.contains("running"), "a run without a stop reason is still going");
}

#[test]
fn test_command_shows_verdict_and_output() {
    use wardcode_cli::view::test_text;
    use wardcode_sandbox::ExecResult;
    let ok = ExecResult { exit_code: 0, stdout: "3 passed".into(), stderr: String::new(), timed_out: false };
    let s = test_text("pytest", &ok, PLAIN);
    assert!(s.contains("✓ passed") && s.contains("3 passed") && s.contains("pytest"));
    let bad = ExecResult { exit_code: 1, stdout: String::new(), stderr: "AssertionError".into(), timed_out: false };
    let s = test_text("pytest", &bad, PLAIN);
    assert!(s.contains("✗ E-TEST failed with exit code 1") && s.contains("AssertionError"));
}

#[test]
fn help_lists_every_command() {
    let h = wardcode_cli::view::help_text(PLAIN);
    for c in ["/help", "/model", "/new", "/resume", "/stop", "/exit"] {
        assert!(h.contains(c), "{c}");
    }
}

#[test]
fn ago_is_short_and_human() {
    use wardcode_cli::view::ago;
    assert_eq!(ago(20), "just now");
    assert_eq!(ago(5 * 60), "5 min ago");
    assert_eq!(ago(3 * 3600 + 100), "3 h ago");
    assert_eq!(ago(2 * 86400 + 5), "2 d ago");
}

#[test]
fn typed_command_is_echoed_with_the_prompt() {
    let line = wardcode_cli::view::command_echo("/status", 80, false);
    assert_eq!(line.trim_end(), "
❯ /status", "a blank line starts each command's block");
}

fn items(n: usize) -> Vec<wardcode_cli::view::MenuItem> {
    (0..n).map(|i| wardcode_cli::view::MenuItem { title: format!("Model {i}"), detail: format!("org/model-{i}:free"), tags: vec![] }).collect()
}

#[test]
fn menu_has_header_context_two_line_items_and_footer() {
    use wardcode_cli::view::{MENU_KEYS, Menu, menu};
    let list = items(3);
    let m = Menu { title: "model · all agents", context: Some(("current", "openrouter/free".into())), items: &list, selected: 1 };
    let out = menu(&m, 60, false);
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].contains("MODEL · ALL AGENTS"), "upper-case header");
    assert!(lines[1].contains("current openrouter/free"));
    assert!(out.contains("› Model 1") || out.contains("›  Model 1"), "{out}");
    let at = lines.iter().position(|l| l.contains("Model 1")).unwrap();
    assert!(lines[at + 1].contains("org/model-1:free"), "the id is on the line under the title");
    assert!(lines.last().unwrap().contains("2/3") && lines.last().unwrap().contains(MENU_KEYS));
}

#[test]
fn menu_scrolls_and_says_how_many_are_hidden() {
    use wardcode_cli::view::{Menu, menu};
    let list = items(12);
    let out = menu(&Menu { title: "model", context: None, items: &list, selected: 9 }, 60, false);
    assert!(out.contains("Model 9") && !out.contains("Model 0
"));
    assert!(out.contains("↑ 5 more") && out.contains("↓ 2 more"), "{out}");
    assert!(out.contains("10/12"));
}

#[test]
fn menu_wraps_long_text_instead_of_cutting() {
    use wardcode_cli::view::{Menu, MenuItem, menu};
    let list = vec![MenuItem {
        title: "Nemotron 3 Nano Omni".into(),
        detail: "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning:free · 128.0k context".into(),
        tags: vec!["current"],
    }];
    let out = menu(&Menu { title: "model", context: None, items: &list, selected: 0 }, 40, false);
    assert!(out.lines().all(|l| l.chars().count() <= 40), "{out}");
    let joined: String = out.lines().map(str::trim).collect::<Vec<_>>().join(" ");
    assert!(joined.contains("128.0k context") && joined.contains("current"), "{out}");
}

#[test]
fn selected_row_gets_a_background_in_color() {
    use wardcode_cli::view::{Menu, menu};
    let list = items(2);
    let out = menu(&Menu { title: "model", context: None, items: &list, selected: 0 }, 60, true);
    assert!(out.contains("48;2;"), "the selected row has a background color");
}

#[test]
fn model_item_drops_the_repeated_free_and_shows_real_data() {
    use wardcode_cli::view::model_item;
    let m = model_item("openrouter/free", "Free Models Router", Some(200_000), true, true);
    assert_eq!(m.title, "Free Models Router");
    assert_eq!(m.detail, "openrouter/free · 200.0k context");
    assert_eq!(m.tags, ["current", "default"]);
    let g = model_item("google/gemma-4-31b-it:free", "Gemma 4 31B (free)", None, false, false);
    assert_eq!((g.title.as_str(), g.detail.as_str()), ("Gemma 4 31B", "google/gemma-4-31b-it:free"));
    assert!(g.tags.is_empty());
}

#[test]
fn warnings_are_yellow() {
    let line = wardcode_cli::view::warn_line("No API key yet", 60, true);
    assert!(line.contains("38;2;251;191;36m▲"), "{line:?}");
}

#[test]
fn long_notice_and_tool_lines_wrap_under_their_text() {
    let st = Style { color: false, width: 30 };
    let n = format_event(&Event::Notice("P-05: 3 turns in a row without any action. Boss, get the team moving.".into()), st);
    assert!(n.lines().count() > 1);
    assert!(n.lines().skip(1).all(|l| l.starts_with("  ")), "{n}");
    assert!(n.lines().all(|l| l.chars().count() <= 30), "{n}");
    let t = format_event(
        &Event::Tool { author: "worker".into(), name: "wrote".into(), detail: "src/very/long/path/to/a/file.py · 10 lines".into() },
        st,
    );
    assert!(t.starts_with("  ⎿ Worker wrote"), "{t}");
    assert!(t.lines().skip(1).all(|l| l.starts_with("    ")), "{t}");
}

#[test]
fn fit_drops_low_priority_parts_then_ends_at_a_word() {
    use wardcode_cli::view::fit;
    assert_eq!(fit("enter send · / commands · tab complete", 100), "enter send · / commands · tab complete");
    assert_eq!(fit("enter send · / commands · tab complete", 25), "enter send · / commands");
    assert_eq!(fit("message the team to continue", 20), "message the team…");
    assert!(fit("message the team to continue", 20).chars().count() <= 20);
    assert_eq!(fit("abc", 0), "");
}

#[test]
fn input_hint_is_never_cut_mid_word() {
    let b = wardcode_cli::view::input_box_hint("", 40, false, "answer or message the team · /new for a new session");
    assert!(b.contains("answer or message the team") && !b.contains("sess"), "{b}");
}

#[test]
fn report_has_a_status_badge_aligned_metrics_and_a_next_step() {
    let mut r = report();
    r.reason = StopReason::Error("the Boss did not create a plan".into());
    r.tokens = 4272;
    let out = report_box(&r, PLAIN);
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].contains("WardCode report") && lines[0].contains("[ERROR]"), "{out}");
    assert!(out.contains("the Boss did not create a plan"));
    for row in ["spent     ", "· 4.3k tokens · $"] {
        assert!(out.contains(row), "{row} in {out}");
    }
    assert!(out.contains("next      type a message to try again"), "{out}");
    let w = lines[0].chars().count();
    assert!(lines.iter().all(|l| l.chars().count() == w), "every line has the same width:\n{out}");
}

#[test]
fn every_stop_reason_has_a_badge() {
    use wardcode_cli::view::outcome_badge;
    assert_eq!(outcome_badge(&StopReason::Completed).0, "DONE");
    assert_eq!(outcome_badge(&StopReason::Question).0, "QUESTION");
    assert_eq!(outcome_badge(&StopReason::Stopped).0, "STOPPED");
    assert_eq!(outcome_badge(&StopReason::Budget).0, "LIMIT");
    assert_eq!(outcome_badge(&StopReason::Error("x".into())).0, "ERROR");
}

#[test]
fn rules_command_shows_the_rules_or_how_to_write_them() {
    use wardcode_cli::view::rules_text;
    use wardcode_core::rules::Rules;
    let r = Rules { text: "- Python 3.12\n- tabs".into(), truncated: false };
    let out = rules_text("D:\\p\\WARDCODE.md", Some(&r), PLAIN);
    assert!(out.contains("D:\\p\\WARDCODE.md") && out.contains("  - Python 3.12\n  - tabs"), "{out}");
    assert!(out.contains("agents cannot change the file") && !out.contains("8 KB"));
    let long = Rules { text: "- x".into(), truncated: true };
    assert!(rules_text("WARDCODE.md", Some(&long), PLAIN).contains("first 8 KB"));
    let none = rules_text("D:\\p\\WARDCODE.md", None, PLAIN);
    assert!(none.contains("no rules yet") && none.contains("one rule per line"), "{none}");
}

fn sample_diff() -> wardcode_git::Diff {
    wardcode_git::Diff {
        files: vec![
            wardcode_git::FileChange { path: "calc.py".into(), added: Some(2), removed: Some(1) },
            wardcode_git::FileChange { path: "logo.png".into(), added: None, removed: None },
        ],
        patch: "diff --git a/calc.py b/calc.py\nindex 1..2 100644\n--- a/calc.py\n+++ b/calc.py\n@@ -1,2 +1,3 @@\n a\n-b\n+B\n+c\n".into(),
    }
}

#[test]
fn diff_lists_files_with_counts_then_the_changes() {
    use wardcode_cli::view::diff_text;
    let out = diff_text("diff · what WardCode changed", &sample_diff(), 200, PLAIN);
    assert!(out.contains("2 files  +2 −1"), "{out}");
    assert!(out.contains("● calc.py  +2 −1") && out.contains("● logo.png  binary"), "{out}");
    assert!(out.contains("── calc.py") && out.contains("  -b\n  +B\n  +c"), "{out}");
    assert!(!out.contains("index 1..2") && !out.contains("+++ b/calc.py"), "git header lines are hidden");
}

#[test]
fn diff_colors_added_and_removed_lines() {
    use wardcode_cli::view::diff_text;
    let out = diff_text("diff", &sample_diff(), 200, Style { color: true, width: 80 });
    assert!(out.contains("\x1b[38;2;74;222;128m+B"), "added lines are green");
    assert!(out.contains("\x1b[38;2;248;113;113m-b"), "removed lines are red");
}

#[test]
fn long_diff_says_how_much_is_hidden() {
    use wardcode_cli::view::diff_text;
    let out = diff_text("diff", &sample_diff(), 3, PLAIN);
    assert!(out.contains("3 more lines not shown"), "{out}");
    assert!(!out.contains("+c"));
}

#[test]
fn empty_diff_says_so() {
    use wardcode_cli::view::diff_text;
    assert!(diff_text("diff", &wardcode_git::Diff::default(), 200, PLAIN).contains("no changes"));
}

#[test]
fn memory_lists_notes_and_marks_the_ones_over_the_limit() {
    use wardcode_cli::view::memory_text;
    use wardcode_store::StoredNote;
    let note = |id: i64, kind: &str, text: &str| StoredNote { id, kind: kind.into(), text: text.into(), created_at: 0 };
    let out = memory_text(&[note(1, "architecture", "calc.py holds the logic"), note(2, "mistake", "pytest needs __init__.py")], PLAIN);
    assert!(out.contains("memory · 2 notes"));
    assert!(out.contains("  #1 architecture\n    calc.py holds the logic"), "{out}");
    assert!(out.contains("/memory forget <n>") && !out.contains("not sent"));
    let many: Vec<StoredNote> = (1..=45).map(|i| note(i, "decision", "x")).collect();
    let out = memory_text(&many, PLAIN);
    assert_eq!(out.matches("not sent: over the limit").count(), 5, "only the newest 40 are sent");
    assert!(memory_text(&[], PLAIN).contains("no notes yet"));
}

#[test]
fn status_shows_how_hard_each_task_is() {
    use wardcode_cli::view::{AgentState, StatusView, status_text};
    use wardcode_store::StoredTask;
    let tasks = [
        StoredTask { id: 1, title: "Parser".into(), description: String::new(), status: "pending".into(), rounds: 0, hard: true, started_at: None, finished_at: None },
        StoredTask { id: 2, title: "Readme".into(), description: String::new(), status: "pending".into(), rounds: 0, hard: false, started_at: None, finished_at: None },
    ];
    let models = RoleModels::same("m");
    let v = StatusView {
        name: "demo",
        path: "/p",
        running: false,
        models: &models,
        agents: [AgentState::Idle; 3],
        status: None,
        tasks: &tasks,
        findings: &[],
        tick: 0,
    };
    let out = status_text(&v, PLAIN);
    assert!(out.contains("#1 Parser pending · hard") && out.contains("#2 Readme pending · easy"), "{out}");
}

#[test]
fn skills_list_shows_source_commit_and_state() {
    use wardcode_cli::view::skills_text;
    use wardcode_core::skills::InstalledSkill;
    let k = |name: &str, enabled: bool| InstalledSkill {
        name: name.into(),
        description: "Work with PDFs".into(),
        source: "anthropics/skills".into(),
        commit: "0123456789abcdef".into(),
        enabled,
    };
    let out = skills_text(&[k("pdf", true)], &[k("tdd", false)], PLAIN);
    assert!(out.contains("● pdf  anthropics/skills@0123456"), "{out}");
    assert!(out.contains("○ tdd  anthropics/skills@0123456 · off"), "{out}");
    assert!(out.contains("/skills add owner/repo"));
    assert!(skills_text(&[], &[], PLAIN).matches("none").count() == 2);
}

#[test]
fn skills_preview_shows_the_text_and_a_warning() {
    use wardcode_cli::view::skills_preview;
    use wardcode_core::skills::{Fetched, FoundSkill, parse_source};
    let f = Fetched {
        source: parse_source("anthropics/skills").unwrap(),
        commit: "abcdef0123".into(),
        skills: vec![FoundSkill {
            name: "pdf".into(),
            description: "d".into(),
            dir: "x".into(),
            head: "---
name: pdf
---
Use pypdf.".into(),
            files: 3,
            bytes: 2048,
        }],
        dir: "x".into(),
    };
    let out = skills_preview(&f, PLAIN);
    assert!(out.contains("anthropics/skills · 1 skill @ abcdef0"), "{out}");
    assert!(out.contains("● pdf  3 files · 2 KB") && out.contains("Use pypdf."), "{out}");
    assert!(out.contains("Read them before installing"));
}

#[test]
fn long_model_ids_break_at_their_own_separators() {
    use wardcode_cli::view::wrap;
    let lines = wrap("nvidia/nemotron-3.5-lightning:free · idle", 26);
    assert!(lines.iter().all(|l| l.chars().count() <= 26), "{lines:?}");
    assert!(!lines.iter().any(|l| l == "e" || l.starts_with("e ·")), "no `fre` / `e` split: {lines:?}");
    assert!(lines[0].ends_with('/') || lines[0].ends_with('-') || lines[0].ends_with(':'), "{lines:?}");
    // A word without separators still breaks, and nothing is lost.
    let hard = wrap(&"x".repeat(30), 10);
    assert_eq!(hard.concat(), "x".repeat(30));
}

#[test]
fn info_is_quiet_and_results_are_plain_text_with_a_green_tick() {
    use wardcode_cli::view::{info_line, ok_line};
    let info = info_line("Downloading…", 80, true);
    assert!(info.contains("[38;2;139;139;150mDownloading"), "info text is muted: {info:?}");
    let ok = ok_line("Saved", 80, true);
    assert!(ok.contains("[38;2;74;222;128m✓"), "{ok:?}");
    assert!(ok.contains("[38;2;228;228;231mSaved"), "the text itself is plain: {ok:?}");
}

#[test]
fn a_failed_tool_call_is_red() {
    let e = Event::Tool { author: "boss".into(), name: "accepted".into(), detail: "✗ tests failed".into() };
    let out = format_event(&e, Style { color: true, width: 80 });
    assert!(out.contains("[38;2;248;113;113m ✗ tests failed"), "{out:?}");
}

#[test]
fn the_idle_mascot_breathes_and_blinks() {
    use wardcode_cli::view::{AgentState, Bar, Mood, status_bar};
    let frame = |tick: u32| {
        let bar = Bar {
            mood: Mood::Idle,
            tick,
            label: "ready",
            model: "m",
            mode: "Standard",
            agents: [AgentState::Idle; 3],
            key: true,
            docker: true,
            status: None,
        };
        status_bar(&bar, 80, true).join("
")
    };
    // The color changes over a few seconds, and the eyes blink now and then.
    let frames: Vec<String> = (0..60).map(frame).collect();
    let distinct: std::collections::HashSet<&String> = frames.iter().collect();
    assert!(distinct.len() > 3, "the idle status bar changes over time");
    assert!(frames.iter().all(|f| f.contains("▐") && f.contains("▌")), "the face is there");
}

#[test]
fn a_file_change_reads_like_a_code_review() {
    use wardcode_cli::view::file_change_text;
    use wardcode_core::filediff::file_change;
    let c = file_change(
        "calc.py",
        Some("def divide(a, b):\n    return a / b\n"),
        "def divide(a, b):\n    if b == 0:\n        raise ValueError\n    return a / b\n",
    );
    let out = file_change_text("worker", &c, PLAIN);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "  ⎿ Worker updated calc.py · +2 −0");
    assert_eq!(lines[1].trim_end(), "        1   def divide(a, b):");
    assert_eq!(lines[2].trim_end(), "        2 +     if b == 0:");
    assert_eq!(lines[3].trim_end(), "        3 +         raise ValueError");
    let new = file_change_text("worker", &file_change("new.py", None, "x\n"), PLAIN);
    assert!(new.starts_with("  ⎿ Worker created new.py · +1 −0"), "{new}");
}

#[test]
fn added_lines_are_green_and_removed_lines_red_on_bands() {
    use wardcode_cli::view::file_change_text;
    use wardcode_core::filediff::file_change;
    let c = file_change("a.py", Some("a\nb\n"), "a\nB\n");
    let out = file_change_text("worker", &c, Style { color: true, width: 80 });
    assert!(out.contains("38;2;74;222;128;48;2;15;42;26m + B"), "added: green on a green band: {out:?}");
    assert!(out.contains("38;2;248;113;113;48;2;52;20;24m - b"), "removed: red on a red band: {out:?}");
}

#[test]
fn code_keeps_its_indentation_when_wrapped() {
    use wardcode_cli::view::wrap_code;
    assert_eq!(wrap_code("        return a / b", 80), ["        return a / b"]);
    assert_eq!(wrap_code("    abcdef", 6), ["    ab", "cdef"]);
    assert_eq!(wrap_code("", 10), [""]);
}

#[test]
fn models_are_shown_the_way_people_read_them() {
    use wardcode_cli::view::display_model;
    assert_eq!(display_model("groq:openai/gpt-oss-120b"), "openai/gpt-oss-120b (Groq)");
    assert_eq!(display_model("openrouter/free"), "openrouter/free");
    assert_eq!(display_model("nvidia/nemotron:free"), "nvidia/nemotron:free");
}

#[test]
fn money_and_plurals_read_naturally() {
    use wardcode_cli::view::{money, plural};
    assert_eq!((money(0.0), money(0.0002), money(1.5)), ("$0".to_string(), "<$0.01".to_string(), "$1.50".to_string()));
    assert_eq!((plural(1u32, "round", "rounds"), plural(3u32, "round", "rounds")), ("1 round".to_string(), "3 rounds".to_string()));
}

#[test]
fn help_lists_every_command_once_in_groups_and_keeps_its_column() {
    use wardcode_cli::commands::COMMANDS;
    use wardcode_cli::view::help_text;
    let out = help_text(PLAIN);
    for (name, _, _, _) in COMMANDS {
        let n = out.lines().filter(|l| l.split_whitespace().next() == Some(name)).count();
        assert_eq!(n, 1, "{name} appears once");
    }
    for group in ["── the team", "── the code", "── the project", "── setup", "── session"] {
        assert!(out.contains(group), "{group}");
    }
    assert!(!out.contains("── other"), "every command has a group");
    // Descriptions start in one column, also after a long command.
    let col = out.lines().find(|l| l.starts_with("  /status")).unwrap().find("agents").unwrap();
    let after_long = out.lines().skip_while(|l| !l.starts_with("  /memory [")).nth(1).unwrap();
    assert_eq!(after_long.find("what"), Some(col), "{after_long:?}");
}

#[test]
fn agent_marks_differ_without_color() {
    use wardcode_cli::view::{AgentState, agent_dot};
    let marks: Vec<String> =
        [AgentState::Idle, AgentState::Waiting, AgentState::Working, AgentState::Done, AgentState::Error].iter().map(|s| agent_dot(*s, 0, false)).collect();
    assert_eq!(marks, ["○", "○", "◉", "✓", "✗"]);
}

#[test]
fn the_status_bar_names_models_short_and_a_shared_provider_once() {
    use wardcode_cli::view::short_models;
    assert_eq!(short_models("groq:openai/gpt-oss-120b", Some("groq:openai/gpt-oss-20b")), "gpt-oss-120b / gpt-oss-20b · Groq");
    assert_eq!(short_models("openrouter/free", Some("z-ai/glm-4.5-air:free")), "openrouter/free / glm-4.5-air:free");
    assert_eq!(short_models("groq:openai/gpt-oss-120b", Some("openrouter/free")), "gpt-oss-120b · Groq / openrouter/free");
    assert_eq!(short_models("groq:openai/gpt-oss-120b", None), "gpt-oss-120b · Groq");
    assert_eq!(short_models("openrouter/free", None), "openrouter/free");
}

#[test]
fn no_status_bar_or_hint_line_is_wider_than_a_narrow_window() {
    use wardcode_cli::view::{AgentState, Bar, Mood, command_hints, status_bar};
    let s = wardcode_core::Status { round: 1, max_rounds: 10, cost: 0.0, budget: 5.0, turn: 12, max_turns: 200, requests: 3, tokens: 61_000 };
    let bar = Bar {
        mood: Mood::Work,
        tick: 0,
        label: "Worker is working…",
        model: "strong openai/gpt-oss-120b · fast openai/gpt-oss-20b · Groq",
        mode: "Standard",
        agents: [AgentState::Waiting, AgentState::Working, AgentState::Waiting],
        key: true,
        docker: true,
        status: Some(&s),
    };
    for w in [40u16, 60, 80] {
        for l in status_bar(&bar, w, false).into_iter().chain(command_hints("/m", w, false)) {
            assert!(l.chars().count() <= w as usize, "{w}: {l}");
        }
    }
}

#[test]
fn the_status_bar_takes_two_lines_at_80_columns() {
    use wardcode_cli::view::{AgentState, Bar, Mood, short_models, status_bar};
    let s = wardcode_core::Status { round: 1, max_rounds: 10, cost: 0.0, budget: 5.0, turn: 12, max_turns: 200, requests: 3, tokens: 61_000 };
    let model = short_models("groq:openai/gpt-oss-120b", Some("groq:openai/gpt-oss-20b"));
    let bar = Bar {
        mood: Mood::Work,
        tick: 0,
        label: "Worker is working…",
        model: &model,
        mode: "Standard",
        agents: [AgentState::Waiting, AgentState::Working, AgentState::Waiting],
        key: true,
        docker: true,
        status: Some(&s),
    };
    let lines = status_bar(&bar, 80, false);
    assert_eq!(lines.len(), 3, "the rule and two lines: {lines:#?}");
    assert!(lines[2].ends_with("$0/$5"), "{lines:#?}");
}

#[test]
fn a_menu_does_not_repeat_the_current_entry() {
    use wardcode_cli::view::{Menu, menu, model_item};
    let items = [model_item("openrouter/free", "Auto (free)", None, true, true), model_item("z-ai/glm-4.5-air:free", "GLM", None, false, false)];
    let m = Menu { title: "model", context: Some(("current", "openrouter/free".into())), items: &items, selected: 0 };
    assert_eq!(menu(&m, 80, false).matches("openrouter/free").count(), 1, "{}", menu(&m, 80, false));
    let others = [model_item("z-ai/glm-4.5-air:free", "GLM", None, false, false)];
    let m = Menu { items: &others, ..m };
    assert!(menu(&m, 80, false).contains("current openrouter/free"), "shown when the current one is not in the list");
}

#[test]
fn a_stuck_report_puts_findings_first_and_marks_the_stuck_task() {
    use wardcode_core::{Report, TaskSummary};
    let r = Report {
        project: "calc".into(),
        reason: StopReason::Stuck { task_id: 2, reason: "the same failure 5 times".into() },
        tasks: vec![
            TaskSummary { id: 1, title: "Logic".into(), status: "accepted".into(), rounds: 1 },
            TaskSummary { id: 2, title: "CLI".into(), status: "in_progress".into(), rounds: 3 },
        ],
        open_findings: vec![(3, "Scanner: possible key".into())],
        requests: 41,
        tokens: 182_000,
        cost: 0.0,
        time: Default::default(),
    };
    let out = report_box(&r, PLAIN);
    assert!(out.find("findings").unwrap() < out.find("tasks").unwrap(), "{out}");
    assert!(out.contains("✗ #2 CLI · 3 rounds · stuck"), "{out}");
    assert!(out.contains("spent     41 requests · 182.0k tokens · $0"), "{out}");
    assert_eq!(out.matches("try differently").count(), 1, "the advice once:
{out}");
}

#[test]
fn a_wrapped_list_never_starts_a_line_with_its_separator() {
    use wardcode_cli::view::wrap;
    let text = "read_file · list_files · run_command · write_file · set_test_command · submit_task";
    for w in [20, 30, 45, 60] {
        let lines = wrap(text, w);
        assert!(lines.iter().all(|l| !l.starts_with('·') && l.chars().count() <= w), "{w}: {lines:?}");
        assert_eq!(lines.join(" "), text, "nothing lost");
    }
}

#[test]
fn short_command_heads_keep_the_help_column() {
    use wardcode_cli::view::help_text;
    let out = help_text(Style { color: false, width: 60 });
    let agent = out.lines().find(|l| l.starts_with("  /agent")).unwrap();
    assert!(agent.starts_with("  /agent <name>     what one agent (boss"), "{agent:?}");
}

#[test]
fn a_report_has_sections_and_stays_inside_the_window() {
    let r = report_box(&report(), PLAIN);
    let lines: Vec<&str> = r.lines().collect();
    assert!(lines.iter().filter(|l| l.starts_with('├') && l.ends_with('┤')).count() >= 2, "{r}");
    assert!(lines.iter().all(|l| l.chars().count() <= 79), "one column short of an 80 window: {r}");
    let widths: Vec<usize> = lines.iter().map(|l| l.chars().count()).collect();
    assert!(widths.windows(2).all(|w| w[0] == w[1]), "every line ends at the same border: {r}");
}

#[test]
fn report_states_have_their_own_colors() {
    use wardcode_cli::view::outcome_badge;
    let color = |r: StopReason| outcome_badge(&r).1;
    let done = color(StopReason::Completed);
    let question = color(StopReason::Question);
    let error = color(StopReason::Error("x".into()));
    let stuck = color(StopReason::Stuck { task_id: 1, reason: "x".into() });
    let all = [done, question, error, stuck];
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

#[test]
fn markdown_line_breaks_leave_no_trailing_spaces() {
    let out = format_event(&chat("boss", "1. Web  \n2. CLI  "), PLAIN);
    assert_eq!(out, "\n◆ Boss\n│ 1. Web\n│ 2. CLI");
}

#[test]
fn a_boss_question_is_a_menu_with_the_recommended_choice_first() {
    use wardcode_cli::view::answer_menu;
    use wardcode_core::{AskOption, Question};
    let opt = |l: &str, d: &str| AskOption { label: l.into(), description: d.into() };
    let q = Question {
        question: "Where should it run?".into(),
        options: vec![opt("Web page", "browser"), opt("Terminal", "a command"), opt("Window", "desktop")],
        recommended: 1,
    };
    let (items, labels) = answer_menu(&q);
    let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, ["Terminal", "Web page", "Window", "Other: type my own answer"]);
    assert_eq!(items[0].tags, ["recommended"]);
    assert!(items[1].tags.is_empty());
    assert_eq!(items[0].detail, "a command");
    assert_eq!(labels, ["Terminal", "Web page", "Window"], "the last item sends nothing: the user types");
}

#[test]
fn the_ask_tool_line_is_not_repeated_under_the_question() {
    let e = Event::Tool { author: "boss".into(), name: "asked the customer".into(), detail: "Where?".into() };
    assert_eq!(format_event(&e, PLAIN), "");
}

#[test]
fn the_report_says_where_the_run_s_time_went() {
    use wardcode_cli::view::{duration, report_box, time_line};
    use wardcode_core::Spent;

    assert_eq!(duration(14), "14 s");
    assert_eq!(duration(591), "9 m 51 s");
    assert_eq!(duration(5_948), "1 h 39 m");

    // The run that prompted this: 99 minutes, of which 1222 s were pauses.
    let t = Spent { model_secs: 4_680, tool_secs: 720, wait_secs: 1_222, total_secs: 5_948 };
    let line = time_line(&t).unwrap();
    assert!(line.starts_with("1 h 39 m"), "the whole run first: {line}");
    assert!(line.contains("1 h 18 m in the model"), "{line}");
    assert!(line.contains("12 m 0 s in tools"), "{line}");
    assert!(line.contains("20 m 22 s in pauses"), "{line}");

    // A run with nothing measured says nothing instead of printing zeros.
    assert_eq!(time_line(&Spent::default()), None);

    let mut r = report();
    r.time = t;
    let box_text = report_box(&r, Style { color: false, width: 80 });
    assert!(box_text.contains("time"), "the box has the line: {box_text}");
    assert!(box_text.contains("in the model"), "{box_text}");
}
