//! Live Crew panel (D-041): every line comes from a real event.
use wardcode_cli::live::{Live, agent_details, clock, live_panel, stages};
use wardcode_core::Event;
use wardcode_core::filediff::file_change;
use wardcode_sandbox::Role;

fn feed(l: &mut Live, events: &[(u64, Event)]) {
    for (ms, e) in events {
        l.on_event(e, *ms);
    }
}

fn task(id: i64, title: &str, status: &str) -> Event {
    Event::TaskUpdate { id, title: title.into(), status: status.into(), hard: true }
}

fn turn(role: &str, task: Option<i64>) -> Event {
    Event::TurnStarted { role: role.into(), task }
}

/// A run in progress: planned, the Worker wrote a file and ran the tests.
fn working() -> Live {
    let mut l = Live::default();
    l.start();
    feed(
        &mut l,
        &[
            (0, Event::Context { rules: true, notes: 3, skills: 2 }),
            (100, turn("boss", None)),
            (2_000, task(1, "Parser", "pending")),
            (2_000, task(2, "CLI", "pending")),
            (5_000, turn("worker", Some(1))),
            (9_000, Event::FileChange { author: "worker".into(), change: file_change("calc.py", None, "a\nb\n") }),
            (12_000, Event::Tool { author: "worker".into(), name: "ran".into(), detail: "$ pytest -q → exit 0".into() }),
        ],
    );
    l
}

fn plain(l: &Live, now: u64, width: u16) -> String {
    live_panel(l, now, width, 0, false).join("\n")
}

#[test]
fn the_clock_reads_minutes_and_seconds() {
    assert_eq!((clock(0), clock(61_000), clock(3_725_000)), ("0:00".into(), "1:01".into(), "62:05".into()));
}

#[test]
fn the_panel_shows_who_works_on_what_and_for_how_long() {
    let out = plain(&working(), 20_000, 80);
    assert!(out.contains("MISSION RUNNING · 0:20"), "{out}");
    assert!(out.contains("◉ Worker    ran $ pytest -q → exit 0 · 0:15"), "the speaker, its action and its turn time:\n{out}");
    assert!(out.contains("○ Boss      last: thinking"), "{out}");
    assert!(out.contains("○ Security  waiting"), "{out}");
}

#[test]
fn stages_follow_the_real_state() {
    let l = working();
    let s = stages(&l, 20_000);
    let marks: Vec<(&str, char)> = s.iter().map(|s| (s.name, s.state)).collect();
    assert_eq!(marks, [("context loaded", '✓'), ("plan", '✓'), ("implementation", '◉'), ("verification", '○')]);
    assert_eq!(s[0].detail, "WARDCODE.md rules · 3 notes · 2 skills");
    assert_eq!(s[1].detail, "2 tasks");
    assert_eq!(s[2].detail, "task 1/2 · Parser · 0:15", "the task's own time, since the Worker took it");

    // Submitted: verification is on. All accepted: everything is done.
    let mut l = working();
    l.on_event(&task(1, "Parser", "submitted"), 21_000);
    assert_eq!(stages(&l, 22_000)[3].state, '◉');
    l.on_event(&task(1, "Parser", "accepted"), 23_000);
    l.on_event(&task(2, "CLI", "accepted"), 24_000);
    let done: Vec<char> = stages(&l, 25_000).iter().map(|s| s.state).collect();
    assert_eq!(done, ['✓', '✓', '✓', '✓']);
}

#[test]
fn before_the_plan_the_boss_is_planning() {
    let mut l = Live::default();
    l.start();
    l.on_event(&turn("boss", None), 0);
    let s = stages(&l, 1_000);
    assert_eq!((s[0].state, s[1].state, s[1].detail.as_str()), ('◉', '◉', "the Boss is planning"));
}

#[test]
fn the_live_log_keeps_the_last_actions_with_their_time() {
    let out = plain(&working(), 20_000, 80);
    let log: Vec<&str> = out.lines().skip_while(|l| !l.contains("── live")).skip(1).collect();
    assert_eq!(log.len(), 2, "{out}");
    assert!(log[0].contains("0:09 Worker created calc.py · +2 −0"), "{out}");
    assert!(log[1].contains("0:12 Worker ran $ pytest -q → exit 0"), "{out}");
}

#[test]
fn a_new_log_line_fades_in() {
    let l = working();
    // 100 ms after the last action it is still dim; 1 s after, fully bright.
    let early = live_panel(&l, 12_100, 80, 0, true).join("\n");
    let later = live_panel(&l, 13_000, 80, 0, true).join("\n");
    assert!(!early.contains("228;228;231mWorker ran"), "not bright yet");
    assert!(later.contains("228;228;231mWorker ran"), "bright after the fade");
}

#[test]
fn folded_it_is_one_line() {
    let mut l = working();
    l.collapsed = true;
    let out = live_panel(&l, 20_000, 120, 0, false);
    assert_eq!(out.len(), 1);
    assert!(out[0].contains("MISSION RUNNING · 0:20 · Worker ran $ pytest -q") && out[0].contains("tab: more"), "{out:?}");
}

#[test]
fn a_finished_run_has_no_speaker() {
    let mut l = working();
    let report = wardcode_core::Report {
        project: "p".into(),
        reason: wardcode_core::StopReason::Stopped,
        tasks: vec![],
        open_findings: vec![],
        requests: 0,
        tokens: 0,
        cost: 0.0,
        time: Default::default(),
    };
    l.on_event(&Event::Finished(report), 30_000);
    assert!(!l.running && l.speaker.is_none());
}

#[test]
fn agent_details_list_its_actions() {
    let out = agent_details(&working(), Role::Worker, "groq/openai/gpt-oss-20b", 80, false);
    assert!(out.contains("agent · Worker"));
    assert!(out.contains("model   groq/openai/gpt-oss-20b"));
    assert!(out.contains("turns   1"));
    assert!(out.contains("0:09 created calc.py · +2 −0") && out.contains("0:12 ran $ pytest -q → exit 0"), "{out}");
    let boss = agent_details(&working(), Role::Boss, "m", 80, false);
    assert!(boss.contains("no actions in this run yet"));
}

#[test]
fn the_current_task_shows_its_request_count() {
    let mut l = working();
    l.on_event(&Event::TaskSpend { id: 1, requests: 23 }, 15_000);
    let s = stages(&l, 20_000);
    assert_eq!(s[2].detail, "task 1/2 · Parser · 0:15 · 23 req");
}

#[test]
fn a_stuck_run_has_its_own_badge() {
    use wardcode_cli::view::{next_step, outcome_badge};
    let stuck = wardcode_core::StopReason::Stuck { task_id: 2, reason: "the same failure 5 times".into() };
    assert_eq!(outcome_badge(&stuck).0, "STUCK");
    assert!(next_step(&stuck).unwrap().contains("what to try differently"));
}

#[test]
fn a_pause_counts_down_in_the_header_and_ends_with_the_next_event() {
    let mut l = working();
    l.on_event(&Event::Waiting { seconds: 5, reason: "per-minute limit".into() }, 20_000);
    let head = |l: &Live, now| live_panel(l, now, 100, 0, false)[0].clone();
    assert!(head(&l, 21_000).contains("waiting 4 s · per-minute limit"), "{}", head(&l, 21_000));
    assert!(!head(&l, 26_000).contains("waiting"), "over when the time is up");
    l.on_event(&Event::Waiting { seconds: 30, reason: "x".into() }, 30_000);
    l.on_event(&Event::Tool { author: "worker".into(), name: "ran".into(), detail: String::new() }, 31_000);
    assert!(!head(&l, 31_500).contains("waiting"), "work started again");
}

#[test]
fn a_pause_is_a_quiet_line_where_there_is_no_live_screen() {
    use wardcode_cli::view::{Style, format_event};
    let line = format_event(&Event::Waiting { seconds: 3, reason: "per-minute limit".into() }, Style { color: false, width: 80 });
    assert_eq!(line, "  … waiting 3 s · per-minute limit");
}

#[test]
fn the_panel_fits_a_narrow_window() {
    let mut l = working();
    l.on_event(&Event::Waiting { seconds: 20, reason: "per-minute limit".into() }, 13_000);
    for w in [40u16, 60] {
        for line in live_panel(&l, 15_000, w, 0, false) {
            assert!(line.chars().count() <= w as usize, "{w}: {line}");
        }
    }
    l.collapsed = true;
    assert!(live_panel(&l, 15_000, 40, 0, false)[0].chars().count() <= 40);
}
