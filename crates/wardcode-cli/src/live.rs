//! Live Crew (D-041): a panel above the input box while the team works. Every line
//! comes from a real event of the core: who has the turn and what it does, the stage
//! of the work, and the last actions. Nothing is invented for the animation.

use std::collections::VecDeque;

use wardcode_core::Event;
use wardcode_sandbox::Role;

use crate::theme::{ACCENT, SUCCESS, MUTED, PANEL, PRIMARY, TEXT, YELLOW, mix, paint, pulse};
use crate::i18n::{tr, tr_dyn, trf};
use crate::view::{author_color, author_name, fit, plural, wrap};

/// Last actions kept for `/agent` and the live log.
const KEEP: usize = 40;
/// Lines of the live log in the panel.
pub const LOG_LINES: usize = 3;
/// A new log line fades in over this many milliseconds and stays bright a little longer.
const FADE_MS: u64 = 400;
const FRESH_MS: u64 = 2_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentLive {
    /// What it does now (or did last): "writing calc.py", "ran $ pytest -q → exit 0".
    pub action: String,
    /// When its current turn began, in ms since the run started.
    pub since_ms: u64,
    pub turns: u32,
    /// Its recent actions, oldest first: (ms since the run started, text).
    pub history: VecDeque<(u64, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskLive {
    pub id: i64,
    pub title: String,
    pub status: String,
    pub hard: bool,
    pub started_ms: Option<u64>,
    pub finished_ms: Option<u64>,
    /// Model requests used on it so far.
    pub requests: u64,
}

/// Everything the panel shows, fed by [`Live::on_event`].
#[derive(Debug, Clone, Default)]
pub struct Live {
    pub running: bool,
    /// Rules, memory notes and skills the run started with.
    pub context: Option<(bool, usize, usize)>,
    pub speaker: Option<Role>,
    /// Boss, Worker, Security.
    pub agents: [AgentLive; 3],
    pub tasks: Vec<TaskLive>,
    /// (ms since the run started, text), oldest first.
    pub log: VecDeque<(u64, String)>,
    /// Only the header line.
    pub collapsed: bool,
    /// A pause before a retry: (until, in ms since the run started; why).
    pub waiting: Option<(u64, String)>,
}

fn slot(role: Role) -> usize {
    match role {
        Role::Boss => 0,
        Role::Worker => 1,
        Role::Security => 2,
    }
}

fn push(q: &mut VecDeque<(u64, String)>, at: u64, text: String) {
    q.push_back((at, text));
    while q.len() > KEEP {
        q.pop_front();
    }
}

/// `m:ss`.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

impl Live {
    /// A new run starts: a fresh panel (the collapsed choice is kept).
    pub fn start(&mut self) {
        *self = Live { running: true, collapsed: self.collapsed, ..Live::default() };
    }

    pub fn on_event(&mut self, e: &Event, now_ms: u64) {
        if !matches!(e, Event::Waiting { .. } | Event::Status(_)) {
            self.waiting = None;
        }
        match e {
            Event::Context { rules, notes, skills } => self.context = Some((*rules, *notes, *skills)),
            Event::TurnStarted { role, task } => {
                let Some(r) = Role::parse(role) else { return };
                self.speaker = Some(r);
                let a = &mut self.agents[slot(r)];
                a.action = tr("thinking").into();
                a.since_ms = now_ms;
                a.turns += 1;
                if let Some(t) = task.and_then(|id| self.tasks.iter_mut().find(|t| t.id == id)) {
                    t.started_ms.get_or_insert(now_ms);
                }
            }
            Event::Tool { author, name, detail } => {
                let name = tr_dyn(name);
                let text = if detail.is_empty() { name } else { format!("{name} {detail}") };
                self.act(author, now_ms, text);
            }
            Event::FileChange { author, change } => {
                let verb = if change.created { tr("created") } else { tr("updated") };
                self.act(author, now_ms, format!("{verb} {} · +{} −{}", change.path, change.added, change.removed));
            }
            Event::Chat { author, .. } => {
                if let Some(r) = Role::parse(author) {
                    self.agents[slot(r)].action = tr("talking in the chat").into();
                }
            }
            Event::TaskUpdate { id, title, status, hard } => {
                let t = match self.tasks.iter_mut().find(|t| t.id == *id) {
                    Some(t) => t,
                    None => {
                        self.tasks.push(TaskLive {
                            id: *id,
                            title: title.clone(),
                            status: String::new(),
                            hard: *hard,
                            started_ms: None,
                            finished_ms: None,
                            requests: 0,
                        });
                        self.tasks.last_mut().expect("just pushed")
                    }
                };
                let changed = t.status != *status;
                t.status = status.clone();
                if status == "accepted" {
                    t.finished_ms.get_or_insert(now_ms);
                }
                if changed && status != "pending" {
                    push(&mut self.log, now_ms, trf("task #{id} {status}", &[("id", &id.to_string()), ("status", &crate::i18n::task_status(status))]));
                }
            }
            Event::Notice(n) => push(&mut self.log, now_ms, format!("▲ {n}")),
            Event::Note(n) => push(&mut self.log, now_ms, format!("· {n}")),
            Event::Finished(_) => {
                self.running = false;
                self.speaker = None;
            }
            Event::TaskSpend { id, requests } => {
                if let Some(t) = self.tasks.iter_mut().find(|t| t.id == *id) {
                    t.requests = *requests;
                }
            }
            Event::Waiting { seconds, reason } => self.waiting = Some((now_ms + seconds * 1000, reason.clone())),
            Event::Status(_) | Event::Ask(_) => {}
        }
    }

    fn act(&mut self, author: &str, now_ms: u64, text: String) {
        let Some(r) = Role::parse(author) else { return };
        let a = &mut self.agents[slot(r)];
        a.action = text.clone();
        push(&mut a.history, now_ms, text.clone());
        push(&mut self.log, now_ms, format!("{} {text}", author_name(author)));
    }
}

/// A stage of the work, from the real state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage {
    pub name: &'static str,
    /// '✓' done, '◉' now, '○' later.
    pub state: char,
    pub detail: String,
}

/// Context, plan, implementation, verification: done, now, or later.
pub fn stages(l: &Live, now_ms: u64) -> Vec<Stage> {
    let total = l.tasks.len();
    let accepted = l.tasks.iter().filter(|t| t.status == "accepted").count();
    let all_done = total > 0 && accepted == total;
    let context = match l.context {
        Some((rules, notes, skills)) => Stage {
            name: "context loaded",
            state: '✓',
            detail: format!(
                "{} · {} · {}",
                if rules { tr("WARDCODE.md rules") } else { tr("no rules") },
                plural(notes as u32, "note", "notes"),
                plural(skills as u32, "skill", "skills")
            ),
        },
        None => Stage { name: "context", state: '◉', detail: tr("loading").into() },
    };
    let plan = if total > 0 {
        Stage { name: "plan", state: '✓', detail: plural(total as u32, "task", "tasks") }
    } else if l.speaker == Some(Role::Boss) {
        Stage { name: "plan", state: '◉', detail: tr("the Boss is planning").into() }
    } else {
        Stage { name: "plan", state: '○', detail: String::new() }
    };
    let current = l.tasks.iter().find(|t| t.status == "pending").or_else(|| l.tasks.iter().find(|t| t.status != "accepted"));
    let implementation = if all_done {
        Stage { name: "implementation", state: '✓', detail: format!("{total}/{total} {}", tr("tasks")) }
    } else if let Some(t) = current.filter(|_| l.running) {
        let took = t.started_ms.map(|s| format!(" · {}", clock(now_ms.saturating_sub(s)))).unwrap_or_default();
        let spent = if t.requests > 0 { format!(" · {} {}", t.requests, tr("req")) } else { String::new() };
        Stage { name: "implementation", state: '◉', detail: format!("{} {}/{total} · {}{took}{spent}", tr("task"), accepted + 1, t.title) }
    } else {
        Stage { name: "implementation", state: '○', detail: String::new() }
    };
    let verification = match l.tasks.iter().find(|t| t.status == "submitted") {
        _ if all_done => Stage { name: "verification", state: '✓', detail: tr("tests and security review passed").into() },
        Some(t) => Stage { name: "verification", state: '◉', detail: trf("task #{id}: tests and security review", &[("id", &t.id.to_string())]) },
        None => Stage { name: "verification", state: '○', detail: tr("after each task").into() },
    };
    vec![context, plan, implementation, verification]
}

fn section(title: &str, width: usize, color: bool, title_c: crate::theme::Rgb) -> String {
    let dashes = width.saturating_sub(title.chars().count() + 4).max(2);
    format!("{} {} {}", paint("──", PANEL, color), paint(&tr_dyn(title), title_c, color), paint(&"─".repeat(dashes), PANEL, color))
}

/// The panel's lines. `now_ms`: ms since the run started.
pub fn live_panel(l: &Live, now_ms: u64, width: u16, tick: u32, color: bool) -> Vec<String> {
    let w = (width as usize).max(30);
    let mut out = Vec::new();
    // A pause before a retry counts down in the header, instead of filling the chat.
    let wait = match &l.waiting {
        Some((until, why)) if *until > now_ms => {
            format!(" · {}", trf("waiting {n} s · {why}", &[("n", &(until - now_ms).div_ceil(1000).to_string()), ("why", &tr_dyn(why))]))
        }
        _ => String::new(),
    };
    let header = format!("{} · {}{wait}", tr("MISSION RUNNING"), clock(now_ms));
    if l.collapsed {
        let who = l.speaker.map(|r| {
            let a = &l.agents[slot(r)];
            format!(" · {} {}", author_name(r.id()), a.action)
        });
        let line = format!("{header}{} · {}", who.unwrap_or_default(), tr("tab: more"));
        out.push(section(&fit(&line, w.saturating_sub(6)), w, color, ACCENT));
        return out;
    }
    // Static: the only motion in the panel is the active agent's ◉.
    out.push(section(&fit(&header, w.saturating_sub(6)), w, color, ACCENT));
    // Agents: who works, on what, for how long.
    let room = w.saturating_sub(13).max(10);
    for r in Role::ALL {
        let a = &l.agents[slot(r)];
        let active = l.speaker == Some(r);
        let (dot, dot_c) = if active { ("◉", pulse(author_color(r.id()), tick)) } else { ("○", PANEL) };
        let text = if active {
            format!("{} · {}", a.action, clock(now_ms.saturating_sub(a.since_ms)))
        } else if a.action.is_empty() {
            tr("waiting").into()
        } else {
            trf("last: {action}", &[("action", &a.action)])
        };
        let lines = wrap(&text, room);
        let first: String = lines.first().cloned().unwrap_or_default();
        let more = if lines.len() > 1 { "…" } else { "" };
        out.push(format!(
            " {} {} {}",
            paint(dot, dot_c, color),
            paint(&format!("{:<9}", author_name(r.id())), if active { author_color(r.id()) } else { MUTED }, color),
            paint(&format!("{first}{more}"), if active { TEXT } else { MUTED }, color)
        ));
    }
    // Stages of the work.
    out.push(section("crew activity", w, color, PRIMARY));
    for s in stages(l, now_ms) {
        let mark_c = match s.state {
            '✓' => SUCCESS,
            '◉' => ACCENT,
            _ => PANEL,
        };
        let detail = fit(&s.detail, w.saturating_sub(21));
        out.push(format!(
            " {} {} {}",
            paint(&s.state.to_string(), mark_c, color),
            paint(&format!("{:<16}", tr(s.name)), if s.state == '○' { MUTED } else { TEXT }, color),
            paint(&detail, MUTED, color)
        ));
    }
    // The last actions; a new one fades in and stays bright for a moment.
    if !l.log.is_empty() {
        out.push(section("live", w, color, PRIMARY));
        let start = l.log.len().saturating_sub(LOG_LINES);
        for (at, text) in l.log.iter().skip(start) {
            let age = now_ms.saturating_sub(*at);
            let c = if age < FADE_MS {
                mix(PANEL, TEXT, age as f32 / FADE_MS as f32)
            } else if age < FRESH_MS {
                TEXT
            } else {
                MUTED
            };
            let c = if text.starts_with('▲') { mix(c, YELLOW, 0.6) } else { c };
            let line = fit(text, w.saturating_sub(8));
            out.push(format!(" {} {}", paint(&format!("{:>5}", clock(*at)), PANEL, color), paint(&line, c, color)));
        }
    }
    out
}

/// `/agent <role>`: what one agent did in this run.
pub fn agent_details(l: &Live, role: Role, model: &str, width: u16, color: bool) -> String {
    let a = &l.agents[slot(role)];
    let mut out = vec![section(&format!("{} · {}", tr("agent"), author_name(role.id())), width as usize, color, PRIMARY)];
    let label = |k: &'static str| format!("{:<7}", tr(k));
    out.push(format!("  {} {}", paint(&label("model"), MUTED, color), paint(model, TEXT, color)));
    out.push(format!("  {} {}", paint(&label("turns"), MUTED, color), paint(&a.turns.to_string(), TEXT, color)));
    let state = if l.speaker == Some(role) {
        trf("working: {action}", &[("action", &a.action)])
    } else if a.action.is_empty() {
        tr("waiting").into()
    } else {
        trf("last: {action}", &[("action", &a.action)])
    };
    out.push(format!("  {} {}", paint(&label("now"), MUTED, color), paint(&state, TEXT, color)));
    if a.history.is_empty() {
        out.push(format!("  {}", paint(tr("no actions in this run yet"), MUTED, color)));
    }
    let room = (width as usize).saturating_sub(10).max(20);
    for (at, text) in a.history.iter().rev().take(15).collect::<Vec<_>>().into_iter().rev() {
        for (i, l) in wrap(text, room).iter().enumerate() {
            let t = if i == 0 { format!("{:>5}", clock(*at)) } else { " ".repeat(5) };
            out.push(format!("  {} {}", paint(&t, PANEL, color), paint(l, MUTED, color)));
        }
    }
    out.join("\n")
}
