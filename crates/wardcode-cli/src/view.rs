//! How WardCode looks in the terminal. Pure functions: text in, text out.
//!
//! Style (owner, 2026-11-21): minimal terminal × pixel art × AI command center.
//! Purple is the accent, plain text is neutral, green means success, red only errors.
//! Authors (2026-11-24): Boss purple ◆, the user cyan ▶, Worker green ●, Security lime ■,
//! System grey ·; agents and the user write behind a bar in their color.
//! Thin lines, short section dividers, one look for every command, and long text
//! (paths, model names) wraps instead of being cut.

use wardcode_core::{Event, Report, RoleModels, Status, StopReason};
use wardcode_sandbox::{ExecResult, Role};
use wardcode_store::{StoredFinding, StoredMessage, StoredRun, StoredTask};

use crate::i18n::{plural_in, tr, tr_dyn, trf};
use crate::theme::{
    ACCENT, BOSS, CYAN, GREEN, GREEN_BG, INK, MUTED, PANEL, RED_BG, PRIMARY, RED, Rgb, SECURITY, SELECT_BG, SUCCESS, SYSTEM, TEXT, USER, WHITE, WORKER, YELLOW, mix,
    paint, paint_on, pulse,
};

/// Output settings: colors on or off, terminal width in columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub color: bool,
    pub width: u16,
}

/// What the welcome banner shows.
#[derive(Debug, Clone, PartialEq)]
pub struct BannerInfo {
    pub version: String,
    pub models: RoleModels,
    pub dir: String,
    pub mode: String,
}

/// The logo: plain blocks, five rows (the owner asked for a smaller, minimal one made of █).
pub const LOGO: [&str; 5] = [
    "█   █  ██  ███  ███   ███  ██  ███  ████",
    "█   █ █  █ █  █ █  █ █    █  █ █  █ █   ",
    "█ █ █ ████ ███  █  █ █    █  █ █  █ ███ ",
    "█ █ █ █  █ █ █  █  █ █    █  █ █  █ █   ",
    " █ █  █  █ █  █ ███   ███  ██  ███  ████",
];
const TAGLINE: &str = "three agents · one project";
pub const PLACEHOLDER: &str = "type a message, /stop to stop";
/// The prompt sign in the input box.
pub const PROMPT: &str = "❯";
/// The text cursor in the input box.
pub const CURSOR: char = '▏';
/// Ticks per cursor blink phase (80 ms ticks: about half a second on, half off).
const BLINK_TICKS: u32 = 6;
/// Columns taken by "● " plus the padded name and a space.
const NAME_COL: usize = 12;
/// Width of a label column in rows like `model   openrouter/free`.
const LABEL_W: usize = 8;
/// Mascot width in columns, plus the gap before the card.
const MASCOT_W: usize = 9;
const MASCOT_GAP: usize = 2;
/// Half-width of the white band that runs over the logo.
const BAND: f32 = 6.0;
/// Command hints shown under the input box.
const MAX_HINTS: usize = 6;

/// Whether the blinking cursor is visible at `tick`.
pub fn cursor_on(tick: u32) -> bool {
    (tick / BLINK_TICKS).is_multiple_of(2)
}

fn cols(s: &str) -> usize {
    s.chars().count()
}

/// Break `text` into lines of at most `width` columns: at spaces when possible;
/// a word longer than a line (a path, a model id) breaks after `/ - : . _ \`
/// when it has one, so `nvidia/nemotron-3.5:free` never splits as `fre` / `e`.
/// Nothing is cut off.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = vec![];
    for para in text.split('\n') {
        let mut line = String::new();
        // A " · " separator stays with the word before it: a list never wraps to a line
        // that starts with "·".
        let mut words: Vec<String> = vec![];
        for word in para.split(' ') {
            match words.last_mut() {
                Some(last) if word == "·" && !last.is_empty() => last.push_str(" ·"),
                _ => words.push(word.to_string()),
            }
        }
        for word in &words {
            let word = word.as_str();
            let (l, w) = (cols(&line), cols(word));
            if l > 0 && l + 1 + w <= width {
                line.push(' ');
                line.push_str(word);
                continue;
            }
            if l > 0 {
                lines.push(std::mem::take(&mut line));
            }
            let mut chars: Vec<char> = word.chars().collect();
            while chars.len() > width {
                let cut = chars[..width]
                    .iter()
                    .rposition(|c| "/-:._\\".contains(*c))
                    .filter(|&i| i > 0)
                    .map_or(width, |i| i + 1);
                lines.push(chars.drain(..cut).collect());
            }
            line = chars.into_iter().collect();
        }
        lines.push(line);
    }
    lines
}

// ---------- agents ----------

/// Display name of a chat author.
pub fn author_name(author: &str) -> &str {
    match author {
        "boss" => "Boss",
        "worker" => "Worker",
        "security" => "Security",
        "human" => tr("You"),
        "system" => tr("System"),
        other => other,
    }
}

pub fn author_color(author: &str) -> Rgb {
    match author {
        "boss" => BOSS,
        "worker" => WORKER,
        "security" => SECURITY,
        "human" => USER,
        _ => SYSTEM,
    }
}

/// The mark in front of an author's name: a different shape for each, so authors
/// are told apart without color too.
pub fn author_mark(author: &str) -> &'static str {
    match author {
        "boss" => "◆",
        "worker" => "●",
        "security" => "■",
        "human" => "▶",
        _ => "·",
    }
}

/// What an agent is doing, shown as a colored dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    /// No team is running.
    Idle,
    /// The team runs, another agent has the turn.
    Waiting,
    /// This agent has the turn.
    Working,
    /// The last run finished well.
    Done,
    /// The last run stopped with an error.
    Error,
}

impl AgentState {
    pub fn label(self) -> &'static str {
        match self {
            AgentState::Idle => tr("idle"),
            AgentState::Waiting => tr("waiting"),
            AgentState::Working => tr("working"),
            AgentState::Done => tr("done"),
            AgentState::Error => tr("error"),
        }
    }
}

/// The mark of an agent state, the same on every screen and readable without color:
/// ○ idle or waiting · ◉ working (breathes) · ✓ done · ✗ error.
pub fn agent_dot(state: AgentState, tick: u32, color: bool) -> String {
    match state {
        AgentState::Idle => paint("○", MUTED, color),
        AgentState::Waiting => paint("○", PANEL, color),
        AgentState::Working => paint("◉", pulse(PRIMARY, tick), color),
        AgentState::Done => paint("✓", SUCCESS, color),
        AgentState::Error => paint("✗", RED, color),
    }
}

/// The plain mark of [`agent_dot`] (for width counts and tests).
pub fn agent_mark(state: AgentState) -> char {
    match state {
        AgentState::Idle | AgentState::Waiting => '○',
        AgentState::Working => '◉',
        AgentState::Done => '✓',
        AgentState::Error => '✗',
    }
}

/// The state of WardCode, shown by the color of the status bar's rook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    /// Waiting for input: the rook breathes slowly.
    Idle,
    /// Agents are working: the label shimmers.
    Work,
    /// Something went wrong: red.
    Error,
    /// The last run went well: green.
    Success,
}

/// The WardCode mascot (own design): a chess rook, the piece that guards. Narrow and
/// symmetric, one colour; on screen a white line runs round its outline ([`mascot_row`]).
/// Five lines, 9 columns each.
pub const MASCOT: [&str; 5] = [
    "██ ███ ██",
    "█████████",
    " ███████ ",
    " ███████ ",
    "█████████",
];

/// The outline of [`MASCOT`]: its cells next to the outside, in order round the shape,
/// clockwise from the middle of the top, as (row, column). Found by walking the shape's
/// border edge by edge, so the line goes down into the gaps between the battlements
/// (sorting the cells by angle made it jump across them).
pub fn mascot_outline() -> Vec<(usize, usize)> {
    let grid: Vec<Vec<bool>> = MASCOT.iter().map(|l| l.chars().map(|c| c != ' ').collect()).collect();
    let filled = |r: isize, c: isize| {
        r >= 0 && c >= 0 && grid.get(r as usize).and_then(|row| row.get(c as usize)).copied().unwrap_or(false)
    };
    // Border edges, clockwise (the shape on the right), as (from corner, to corner, cell);
    // a corner is (x, y) = (column, row) of the grid lines.
    type Corner = (isize, isize);
    let mut edges: Vec<(Corner, Corner, (usize, usize))> = Vec::new();
    for (r, row) in grid.iter().enumerate() {
        for (c, &on) in row.iter().enumerate() {
            if !on {
                continue;
            }
            let (x, y) = (c as isize, r as isize);
            let cell = (r, c);
            if !filled(y - 1, x) {
                edges.push(((x, y), (x + 1, y), cell));
            }
            if !filled(y, x + 1) {
                edges.push(((x + 1, y), (x + 1, y + 1), cell));
            }
            if !filled(y + 1, x) {
                edges.push(((x + 1, y + 1), (x, y + 1), cell));
            }
            if !filled(y, x - 1) {
                edges.push(((x, y + 1), (x, y), cell));
            }
        }
    }
    // Start on the top edge of the middle battlement and follow the edges round.
    let mid = (MASCOT[0].chars().count() / 2) as isize;
    let Some(start) = edges.iter().position(|e| e.0 == (mid, 0)) else { return vec![] };
    let mut order: Vec<(usize, usize)> = Vec::new();
    let mut at = start;
    for _ in 0..edges.len() {
        let (_, to, cell) = edges[at];
        if !order.contains(&cell) {
            order.push(cell);
        }
        match edges.iter().position(|e| e.0 == to) {
            Some(next) if next != start => at = next,
            _ => break,
        }
    }
    order
}

/// Cells of the white line's tail.
const TRAIL: usize = 6;

/// The rook's colour in column `col`: one purple lit like a round tower (the owner asked
/// for volume), brightest a little left of the middle, darker towards the edges, most on
/// the right, away from the light.
pub fn mascot_shade(col: usize) -> Rgb {
    let w = MASCOT[0].chars().count().max(2) as f32 - 1.0;
    let x = col as f32 / w;
    let light = 0.38;
    // 1 at the highlight, falling off faster on the far (right) side.
    let d = if x < light { (light - x) / light * 0.75 } else { (x - light) / (1.0 - light) * 1.15 };
    let lit = (1.0 - d * d).clamp(0.0, 1.0);
    let dark = mix(PRIMARY, Rgb(0x1A, 0x05, 0x33), 0.62);
    let bright = mix(PRIMARY, WHITE, 0.30);
    if lit > 0.75 { mix(PRIMARY, bright, (lit - 0.75) / 0.25) } else { mix(dark, PRIMARY, lit / 0.75) }
}

/// Row `row` of the mascot at `tick`: one purple shaded for volume ([`mascot_shade`]),
/// with a white line and its fading tail running round the outline (about two seconds a
/// lap).
pub fn mascot_row(row: usize, tick: u32, color: bool) -> String {
    let line = MASCOT[row];
    if !color {
        return line.to_string();
    }
    let outline = mascot_outline();
    let n = outline.len().max(1);
    let head = tick as usize % n;
    let mut out = String::new();
    for (c, ch) in line.chars().enumerate() {
        if ch == ' ' {
            out.push(ch);
            continue;
        }
        let glow = outline.iter().position(|&p| p == (row, c)).map_or(0.0, |i| {
            let behind = (head + n - i) % n;
            if behind < TRAIL { 1.0 - behind as f32 / TRAIL as f32 } else { 0.0 }
        });
        let k = mix(mascot_shade(c), WHITE, glow);
        out.push_str(&format!("\x1b[38;2;{};{};{}m{ch}", k.0, k.1, k.2));
    }
    out.push_str("\x1b[0m");
    out
}

/// The face in the status bar: its eyes show the state (idle blinks now and then, work
/// looks around, an error crosses them, success smiles); its color too.
pub fn mini_mascot(mood: Mood, tick: u32) -> &'static str {
    match mood {
        Mood::Idle if tick % 40 < 2 => "▐- -▌",
        Mood::Idle => "▐◕ ◕▌",
        Mood::Work => ["▐◕ ◕▌", "▐◔ ◔▌", "▐◕ ◕▌", "▐◑ ◑▌"][(tick / 3 % 4) as usize],
        Mood::Error => "▐× ×▌",
        Mood::Success => "▐^ ^▌",
    }
}

fn mood_color(mood: Mood) -> Rgb {
    match mood {
        Mood::Idle | Mood::Work => PRIMARY,
        Mood::Error => RED,
        Mood::Success => SUCCESS,
    }
}

/// `line` with a purple → magenta base and a white band at a position set by `tick`.
pub fn shimmer(line: &str, tick: u32, color: bool) -> String {
    if !color {
        return line.to_string();
    }
    let n = cols(line);
    let span = n as f32 + 2.0 * BAND;
    let center = (tick as f32 * 3.0) % span - BAND;
    let mut out = String::new();
    for (i, ch) in line.chars().enumerate() {
        if ch == ' ' {
            out.push(ch);
            continue;
        }
        let base = mix(PRIMARY, ACCENT, i as f32 / (n.max(2) - 1) as f32);
        let glow = (1.0 - (i as f32 - center).abs() / BAND).max(0.0);
        let c = mix(base, WHITE, glow);
        out.push_str(&format!("\x1b[38;2;{};{};{}m{ch}", c.0, c.1, c.2));
    }
    out.push_str("\x1b[0m");
    out
}

// ---------- building blocks ----------

/// A short section divider: `── title ──────`.
pub fn section(title: &str, color: bool) -> String {
    let title = tr_dyn(title);
    let tail = "─".repeat(18usize.saturating_sub(cols(&title)).max(4));
    format!("{} {} {}", paint("──", PANEL, color), paint(&title, PRIMARY, color), paint(&tail, PANEL, color))
}

/// `  label   value`, the value wrapped under itself.
pub fn row(label: &str, value: &str, width: u16, color: bool) -> String {
    row_colored(label, value, TEXT, width, color)
}

fn row_colored(label: &str, value: &str, value_color: Rgb, width: u16, color: bool) -> String {
    let (label, value) = (tr_dyn(label), tr_dyn(value));
    let indent = 2 + LABEL_W + 1;
    let room = (width as usize).saturating_sub(indent).max(10);
    let pad = " ".repeat(indent);
    wrap(&value, room)
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let head = if i == 0 { format!("  {}", paint(&format!("{label:<LABEL_W$}"), MUTED, color)) } else { pad[1..].to_string() };
            format!("{head} {}", paint(l, value_color, color))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A neutral line: `● text`.
/// A secondary line: what WardCode says about what it does. Quiet on purpose.
pub fn info_line(text: &str, width: u16, color: bool) -> String {
    marked("·", MUTED, text, MUTED, width, color)
}

/// A command the user typed, kept above its answer: `❯ /status`.
/// Starts a block with a blank line, so each command and its answer stand apart.
pub fn command_echo(text: &str, width: u16, color: bool) -> String {
    format!("
{}", marked(PROMPT, ACCENT, text, TEXT, width, color))
}

/// A success line: `✓ text` in cyan.
/// A result: the cyan tick marks it; the text stays plain so long lines read well.
pub fn ok_line(text: &str, width: u16, color: bool) -> String {
    marked("✓", SUCCESS, text, TEXT, width, color)
}

/// A warning line: `▲ text`.
pub fn warn_line(text: &str, width: u16, color: bool) -> String {
    marked("▲", YELLOW, text, TEXT, width, color)
}

fn marked(mark: &str, mark_color: Rgb, text: &str, text_color: Rgb, width: u16, color: bool) -> String {
    let lines = wrap(&tr_dyn(text), (width as usize).saturating_sub(2).max(10));
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let head = if i == 0 { paint(mark, mark_color, color) } else { " ".into() };
            format!("{head} {}", paint(l, text_color, color))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// An error with a short code, what happened, why and how to fix it.
pub fn error_block(code: &str, title: &str, why: Option<&str>, fix: Option<&str>, width: u16, color: bool) -> String {
    let mut s = format!("{} {} {}", paint("✗", RED, color), paint(code, RED, color), paint(&tr_dyn(title), TEXT, color));
    if let Some(w) = why {
        s.push('\n');
        s.push_str(&row_colored("why", w, MUTED, width, color));
    }
    if let Some(f) = fix {
        s.push('\n');
        s.push_str(&row("fix", f, width, color));
    }
    s
}

/// 3400 → "3.4k", 2_500_000 → "2.5M".
pub fn short_number(n: u64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 1_000 => format!("{:.1}k", n as f64 / 1e3),
        n => n.to_string(),
    }
}

/// "5 min ago" style age for the session list.
pub fn ago(seconds: i64) -> String {
    match seconds {
        s if s < 60 => tr("just now").into(),
        s if s < 3600 => trf("{n} min ago", &[("n", &(s / 60).to_string())]),
        s if s < 86_400 => trf("{n} h ago", &[("n", &(s / 3600).to_string())]),
        s => trf("{n} d ago", &[("n", &(s / 86_400).to_string())]),
    }
}

// ---------- banner ----------

/// Ticks (80 ms) of the logo's show at start: it slides in from the left, glitters for a
/// while, slides back out to the left and is gone (the owner's call: once per start).
pub const LOGO_IN: u32 = 15;
pub const LOGO_HOLD: u32 = 50;
pub const LOGO_OUT: u32 = 15;
/// A tick in the middle of the show: the whole logo is there.
pub const LOGO_SHOWN: u32 = LOGO_IN + LOGO_HOLD / 2;

/// How many columns of a `width`-wide logo are out at `tick`: easing out on the way in,
/// easing in on the way back, none after the show.
pub fn logo_columns(tick: u32, width: usize) -> usize {
    let w = width as f32;
    let part = |t: u32, len: u32| t as f32 / len as f32;
    let out = if tick < LOGO_IN {
        1.0 - (1.0 - part(tick, LOGO_IN)).powi(3)
    } else if tick < LOGO_IN + LOGO_HOLD {
        1.0
    } else if tick < LOGO_IN + LOGO_HOLD + LOGO_OUT {
        1.0 - part(tick - LOGO_IN - LOGO_HOLD, LOGO_OUT).powi(3)
    } else {
        0.0
    };
    (w * out).round().clamp(0.0, w) as usize
}

/// The welcome banner: logo, tagline, the mascot and a compact card with the crew.
/// In color mode the logo slides in, glitters and slides away ([`logo_columns`]).
pub fn banner(info: &BannerInfo, st: Style, tick: u32) -> String {
    let width = st.width as usize;
    let mut s = String::new();
    let logo: Option<&[&str]> = if width >= cols(LOGO[0]) + 2 { Some(&LOGO) } else { None };
    let tagline = format!("{}  ·  v{}", tr(TAGLINE), info.version);
    match logo {
        Some(logo) => {
            let w = cols(logo[0]);
            let shown = if st.color { logo_columns(tick, w) } else { w };
            for line in logo.iter() {
                // Its right end comes out first, as if it drove in from behind the edge.
                // Steady colours (the owner's call: the logo does not shimmer): purple to
                // magenta across the word, each letter keeping its colour as it moves.
                for (j, ch) in line.chars().enumerate().skip(w - shown) {
                    let c = mix(PRIMARY, ACCENT, j as f32 / (w.max(2) - 1) as f32);
                    s.push_str(&if ch == ' ' { " ".to_string() } else { paint(&ch.to_string(), c, st.color) });
                }
                s.push_str(&" ".repeat(w - shown));
                s.push('\n');
            }
            // The tagline types itself in after the logo.
            let typed = if st.color { tick.saturating_sub(LOGO_IN).saturating_mul(4) as usize } else { usize::MAX };
            let visible: String = tagline.chars().take(typed).collect();
            let pad = " ".repeat(cols(&tagline) - cols(&visible));
            s.push_str(&format!("{}{pad}", paint(&visible, MUTED, st.color)));
        }
        None => {
            s.push_str(&paint("WARDCODE", ACCENT, st.color));
            s.push_str("  ");
            s.push_str(&paint(&tagline, MUTED, st.color));
        }
    }
    s.push_str("\n\n");
    let with_mascot = width >= 30 + MASCOT_W + MASCOT_GAP;
    let card_w = if with_mascot { width - MASCOT_W - MASCOT_GAP } else { width };
    let card = crew_card(info, card_w as u16, st.color);
    if !with_mascot {
        s.push_str(&card);
        s.push('\n');
        return s;
    }
    let pet = MASCOT;
    let blank = " ".repeat(MASCOT_W);
    for (i, line) in card.lines().enumerate() {
        let left = match pet.get(i) {
            Some(_) => mascot_row(i, tick, st.color),
            None => blank.clone(),
        };
        s.push_str(&format!("{left}{}{line}\n", " ".repeat(MASCOT_GAP)));
    }
    s
}

/// The crew card: one line per agent with its state and model, then folder and mode.
fn crew_card(info: &BannerInfo, width: u16, color: bool) -> String {
    let m = &info.models;
    let mut lines = vec![section("crew", color)];
    for (role, model) in [(Role::Boss, &m.boss), (Role::Worker, &m.worker), (Role::Security, &m.security)] {
        lines.push(agent_line(role, model, AgentState::Idle, 0, width, color));
    }
    lines.push(row("folder", &info.dir, width, color));
    lines.push(row("mode", &info.mode, width, color));
    lines.join("\n")
}

/// A model as people read it: OpenRouter ids as they are ("openrouter/free"), others with
/// their provider after the id ("openai/gpt-oss-120b (Groq)"), never the internal
/// "groq:…" form.
pub fn display_model(model: &str) -> String {
    let (provider, id) = wardcode_llm::providers::split_team_model(model);
    if provider.id == wardcode_llm::providers::OPENROUTER.id {
        id.to_string()
    } else {
        format!("{id} ({})", provider.name)
    }
}

/// A model id without its vendor, for the status bar ("gpt-oss-120b"); OpenRouter's own
/// router ids stay whole ("openrouter/free"). The full ids are in `/agents`.
fn short_id(id: &str) -> &str {
    if id.starts_with("openrouter/") { id } else { id.rsplit('/').next().unwrap_or(id) }
}

/// The status-bar model label: "gpt-oss-120b · Groq", "openrouter/free"; with routing
/// "gpt-oss-120b / gpt-oss-20b · Groq" (strong / fast, a shared provider named once).
pub fn short_models(strong: &str, fast: Option<&str>) -> String {
    use wardcode_llm::providers::{OPENROUTER, split_team_model};
    let one = |m: &str| {
        let (p, id) = split_team_model(m);
        if p.id == OPENROUTER.id { short_id(id).to_string() } else { format!("{} · {}", short_id(id), p.name) }
    };
    let Some(fast) = fast else { return one(strong) };
    let ((ps, s), (pf, f)) = (split_team_model(strong), split_team_model(fast));
    if ps.id == pf.id {
        let tail = if ps.id == OPENROUTER.id { String::new() } else { format!(" · {}", ps.name) };
        format!("{} / {}{tail}", short_id(s), short_id(f))
    } else {
        format!("{} / {}", one(strong), one(fast))
    }
}

/// Money without noise: "$0" on free models, "<$0.01", otherwise cents.
pub fn money(usd: f64) -> String {
    if usd <= 0.0 {
        "$0".into()
    } else if usd < 0.01 {
        "<$0.01".into()
    } else {
        format!("${usd:.2}")
    }
}

/// "1 round", "3 rounds".
pub fn plural(n: impl std::fmt::Display + PartialEq<u32> + Copy, one: &str, many: &str) -> String {
    let count: u64 = n.to_string().parse().unwrap_or(0);
    format!("{n} {}", plural_in(crate::i18n::lang(), count, one, many))
}

/// `● Boss      model · state`, wrapped if the model id is long.
pub fn agent_line(role: Role, model: &str, state: AgentState, tick: u32, width: u16, color: bool) -> String {
    let name = author_name(role.id());
    let room = (width as usize).saturating_sub(NAME_COL).max(10);
    let text = format!("{} · {}", display_model(model), state.label());
    let body: Vec<String> = wrap(&text, room)
        .iter()
        .map(|l| match l.rsplit_once(" · ") {
            Some((m, s)) => format!("{} {}", paint(m, TEXT, color), paint(&format!("· {s}"), MUTED, color)),
            None => paint(l, TEXT, color),
        })
        .collect();
    format!(
        "{} {} {}",
        agent_dot(state, tick, color),
        paint(&format!("{name:<9}"), author_color(role.id()), color),
        body.join(&format!("\n{}", " ".repeat(NAME_COL)))
    )
}

// ---------- chat ----------

/// Marks `**bold**` while wrapping; one column each, so a line can only come out shorter.
const BOLD: char = '\u{E000}';

/// A message of an agent or the user: a blank line, the author's mark and name, then
/// the text behind a bar in the author's color. Fenced code keeps its indentation.
fn message_block(author: &str, text: &str, st: Style) -> String {
    let c = author_color(author);
    let bar = paint("│", mix(c, PANEL, 0.45), st.color);
    let room = (st.width as usize).saturating_sub(3).max(20);
    let mut out = vec![
        String::new(),
        format!("{} {}", paint(author_mark(author), c, st.color), bold(&paint(author_name(author), c, st.color), st.color)),
    ];
    let (mut in_code, mut strong) = (false, false);
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            out.push(format!("{bar} {}", paint(line.trim(), MUTED, st.color)));
            continue;
        }
        if in_code {
            for piece in wrap_code(line, room) {
                out.push(format!("{bar} {}", paint(&piece, CODE, st.color)));
            }
            continue;
        }
        // Markdown ends a line with two spaces for a break: drop them.
        for piece in wrap(&line.trim_end().replace("**", &BOLD.to_string()), room) {
            out.push(format!("{bar} {}", styled(&piece, &mut strong, st.color)));
        }
    }
    out.join("\n")
}

/// Code inside a message: a little dimmer than prose.
const CODE: Rgb = Rgb(0xC4, 0xC4, 0xCC);

fn bold(s: &str, color: bool) -> String {
    if color { format!("\x1b[1m{s}") } else { s.to_string() }
}

/// One line of prose: the [`BOLD`] marks switch bold on and off (and are dropped);
/// `strong` carries the state to the next line.
fn styled(line: &str, strong: &mut bool, color: bool) -> String {
    let mut out = String::new();
    for (i, part) in line.split(BOLD).enumerate() {
        if i > 0 {
            *strong = !*strong;
        }
        if part.is_empty() {
            continue;
        }
        let p = paint(part, TEXT, color);
        out.push_str(&if *strong { bold(&p, color) } else { p });
    }
    out
}

/// One chat entry. `Status` and `Finished` produce no line. Long text wraps under the text column.
pub fn format_event(e: &Event, st: Style) -> String {
    match e {
        Event::Chat { author, text } => {
            let system = !matches!(author.as_str(), "boss" | "worker" | "security" | "human");
            if system {
                // System lines stay quiet: one muted line, no frame.
                let name = format!("{:<9}", author_name(author));
                let indent = " ".repeat(NAME_COL);
                let room = (st.width as usize).saturating_sub(NAME_COL).max(20);
                let body: Vec<String> =
                    text.lines().flat_map(|l| wrap(l, room)).map(|l| paint(&l, SYSTEM, st.color)).collect();
                return format!(
                    "{} {} {}",
                    paint(author_mark(author), SYSTEM, st.color),
                    paint(&name, SYSTEM, st.color),
                    body.join(&format!("
{indent}"))
                );
            }
            message_block(author, text, st)
        }
        Event::Tool { author, name, detail } => {
            // The question itself is already the Boss's message right above, with its options.
            if name == "asked the customer" {
                return String::new();
            }
            // "  ⎿ Worker wrote calc.py · 42 lines": who, what, and a short summary.
            let who = author_name(author).to_string();
            let name = &tr_dyn(name);
            let failed = detail.starts_with('✗');
            let room = (st.width as usize).saturating_sub(4).max(20);
            let head = format!("{who} {name}");
            let text = if detail.is_empty() { head.clone() } else { format!("{head} {detail}") };
            let detail_c = if failed { RED } else { MUTED };
            wrap(&text, room)
                .iter()
                .enumerate()
                .map(|(i, l)| match (i, l.strip_prefix(head.as_str())) {
                    (0, Some(rest)) => format!(
                        "  {} {} {}{}",
                        paint("⎿", PANEL, st.color),
                        paint(&who, mix(author_color(author), MUTED, 0.35), st.color),
                        paint(name, TEXT, st.color),
                        paint(rest, detail_c, st.color)
                    ),
                    _ => format!("    {}", paint(l, detail_c, st.color)),
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        Event::FileChange { author, change } => file_change_text(author, change, st),
        Event::Notice(n) => marked("▲", YELLOW, n, TEXT, st.width, st.color),
        // The question is also a Boss message in the chat; the menu offers its options.
        Event::Ask(_) => String::new(),
        Event::Note(n) => marked("·", MUTED, n, MUTED, st.width, st.color),
        // Shown by the live panel, not as chat lines.
        Event::Status(_)
        | Event::Finished(_)
        | Event::Context { .. }
        | Event::TurnStarted { .. }
        | Event::TaskUpdate { .. }
        | Event::TaskSpend { .. } => String::new(),
        // A passing pause: shown live, as a quiet line only where there is no live screen.
        Event::Waiting { seconds, reason } => {
            format!("  {}", paint(&trf("… waiting {seconds} s · {reason}", &[("seconds", &seconds.to_string()), ("reason", &tr_dyn(reason))]), MUTED, st.color))
        }
    }
}

/// Break a line of code into pieces of at most `width` columns, keeping every space
/// (indentation matters in code; [`wrap`] is for prose and drops it).
pub fn wrap_code(line: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    chars.chunks(width.max(1)).map(|c| c.iter().collect()).collect()
}

/// A file write: `⎿ Worker updated calc.py · +3 −1`, then the changed lines with their
/// numbers, added on green, removed on red, a little unchanged context around them.
pub fn file_change_text(author: &str, c: &wardcode_core::filediff::FileChange, st: Style) -> String {
    use wardcode_core::filediff::DiffLine;
    let col = st.color;
    let who = author_name(author);
    let verb = if c.created { tr("created") } else { tr("updated") };
    let mut out = vec![format!(
        "  {} {} {} {} {} {}",
        paint("⎿", PANEL, col),
        paint(who, mix(author_color(author), MUTED, 0.35), col),
        paint(verb, TEXT, col),
        paint(&c.path, TEXT, col),
        paint(&format!("· +{}", c.added), GREEN, col),
        paint(&format!("−{}", c.removed), RED, col)
    )];
    // "    12 + text": a number column, a sign, the code; long lines wrap under the code.
    let width = st.width as usize;
    let room = width.saturating_sub(12).max(20);
    for line in &c.lines {
        let (no, sign, text, fg, bg) = match line {
            DiffLine::Same(n, t) => (*n, ' ', t.as_str(), MUTED, None),
            DiffLine::Added(n, t) => (*n, '+', t.as_str(), GREEN, Some(GREEN_BG)),
            DiffLine::Removed(n, t) => (*n, '-', t.as_str(), RED, Some(RED_BG)),
            DiffLine::Gap => {
                out.push(format!("      {}", paint("⋮", PANEL, col)));
                continue;
            }
        };
        for (i, part) in wrap_code(&text.replace('\t', "    "), room).iter().enumerate() {
            let num = if i == 0 { format!("{no:>5}") } else { " ".repeat(5) };
            let mark = if i == 0 { sign } else { ' ' };
            let body = format!(" {mark} {part}");
            let painted = match bg {
                // The band runs to the edge, like a code review.
                Some(bg) if col => paint_on(&format!("{body:<w$}", w = room + 3), fg, bg, true),
                _ => paint(&body, fg, col),
            };
            out.push(format!("    {}{painted}", paint(&num, PANEL, col)));
        }
    }
    if c.hidden > 0 {
        out.push(format!("      {}", paint(&trf("… {n} more lines · /diff shows everything", &[("n", &c.hidden.to_string())]), MUTED, col)));
    }
    out.join("\n")
}

/// The run counters in one line.
pub fn status_line(s: &Status, mode: &str) -> String {
    format!(
        "round {}/{} · ${:.4} / ${:.2} · turn {}/{} · {mode}",
        s.round, s.max_rounds, s.cost, s.budget, s.turn, s.max_turns
    )
}

// ---------- input ----------

/// How the input box is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// Waiting for the user: purple border.
    Ready,
    /// The user is typing: accent border.
    Typing,
    /// The team is working and nothing is typed: quiet border.
    Busy,
}

/// The input box: the main element of the screen. Four lines: a border with a
/// title, the prompt line, a help line, and the bottom border.
pub struct InputView<'a> {
    pub buffer: &'a str,
    pub hint: &'a str,
    pub title: &'a str,
    pub help: &'a str,
    /// `Some(true)` draws the cursor, `Some(false)` keeps its cell blank (blink off), `None` has none.
    pub cursor: Option<bool>,
    /// Where the cursor stands, in characters from the start; `None` is the end.
    pub at: Option<usize>,
    pub focus: Focus,
}

/// Fit `text` into `room` columns without cutting a word: first drop the last
/// " · " parts (they are the least important), then end at a whole word with "…".
pub fn fit(text: &str, room: usize) -> String {
    if cols(text) <= room {
        return text.to_string();
    }
    if room == 0 {
        return String::new();
    }
    let mut parts: Vec<&str> = text.split(" · ").collect();
    while parts.len() > 1 {
        parts.pop();
        let t = parts.join(" · ");
        if cols(&t) <= room {
            return t;
        }
    }
    let head: String = parts[0].chars().take(room - 1).collect();
    let head = match head.rfind(' ') {
        Some(i) if i > 0 => head[..i].trim_end().to_string(),
        _ => head,
    };
    format!("{head}…")
}

/// The hint in an empty box: lighter than other muted text, so it is easy to read.
const PLACEHOLDER_C: Rgb = Rgb(0xA1, 0xA1, 0xAA);

/// The input box: a border with a title, the prompt line, the bottom border, and under
/// the box (outside it) the keys that work now.
pub fn input_panel(v: &InputView, width: u16, color: bool) -> String {
    let w = (width as usize).max(16);
    let inner = w - 6; // "│  " + "  │": a little air inside the box
    let room = inner - 2 - usize::from(v.cursor.is_some()); // "❯ " and the cursor cell
    let border_color = match v.focus {
        Focus::Ready => PRIMARY,
        Focus::Typing => ACCENT,
        Focus::Busy => PANEL,
    };
    let border = |s: &str| paint(s, border_color, color);
    let caret = match v.cursor {
        Some(true) => paint(&CURSOR.to_string(), ACCENT, color),
        Some(false) => " ".to_string(),
        None => String::new(),
    };
    let hint = tr_dyn(v.hint);
    // A pasted text keeps its line breaks; in the one-line box they show as ⏎.
    let shown = v.buffer.replace('\n', "⏎");
    let (body, used) = if v.buffer.is_empty() {
        let text = fit(&hint, room);
        (format!("{caret}{}", paint(&text, PLACEHOLDER_C, color)), cols(&text))
    } else {
        // The part of the text around the cursor that fits; the cursor between its letters.
        let chars: Vec<char> = shown.chars().collect();
        let n = chars.len();
        let at = v.at.unwrap_or(n).min(n);
        let start = at.saturating_sub(room).min(n.saturating_sub(room));
        let end = (start + room).min(n);
        let before: String = chars[start..at].iter().collect();
        let after: String = chars[at..end].iter().collect();
        (format!("{}{caret}{}", paint(&before, TEXT, color), paint(&after, TEXT, color)), end - start)
    };
    let pad = " ".repeat(room - used);
    let title = fit(&tr_dyn(v.title), w.saturating_sub(8));
    let help = fit(&tr_dyn(v.help), w.saturating_sub(2));
    // "╭─ " + title + " " + dashes + "╮" is exactly `w` columns.
    let top_line = format!(
        "{}{}{}",
        border("╭─ "),
        paint(&title, if v.focus == Focus::Busy { MUTED } else { border_color }, color),
        border(&format!(" {}╮", "─".repeat(w - 5 - cols(&title))))
    );
    // The keys go under the box, apart from what is typed.
    format!(
        "{top_line}\n{}  {} {body}{pad}  {}\n{}\n  {}",
        border("│"),
        paint(PROMPT, ACCENT, color),
        border("│"),
        border(&format!("╰{}╯", "─".repeat(w - 2))),
        paint(&help, MUTED, color),
    )
}

/// The input box with the default hint.
pub fn input_box(buffer: &str, width: u16, color: bool) -> String {
    input_box_hint(buffer, width, color, PLACEHOLDER)
}

/// The input box with a custom hint shown while it is empty.
pub fn input_box_hint(buffer: &str, width: u16, color: bool, hint: &str) -> String {
    input_box_cursor(buffer, width, color, hint, None)
}

/// The input box with an optional cursor (see [`InputView::cursor`]).
pub fn input_box_cursor(buffer: &str, width: u16, color: bool, hint: &str, cursor: Option<bool>) -> String {
    let focus = if buffer.is_empty() { Focus::Ready } else { Focus::Typing };
    let v = InputView { buffer, hint, title: "message", help: DEFAULT_HELP, cursor, at: None, focus };
    input_panel(&v, width, color)
}

pub const DEFAULT_HELP: &str = "enter send · / commands · @ files · tab complete · ↑ earlier messages · alt+v picture";

/// Project files under the box for an "@" being typed; the first one is what Tab picks.
pub fn file_hints(found: &[&String], width: u16, color: bool) -> Vec<String> {
    if found.is_empty() {
        return vec![format!("   {}", paint(tr("no such file in the project"), MUTED, color))];
    }
    let room = (width as usize).saturating_sub(4).max(10);
    let mut lines: Vec<String> = found
        .iter()
        .take(MAX_HINTS)
        .enumerate()
        .map(|(i, f)| {
            let mark = if i == 0 { paint("›", ACCENT, color) } else { " ".into() };
            // A long path keeps its end: the file name matters most.
            let n = cols(f);
            let shown: String = if n > room { format!("…{}", f.chars().skip(n - room + 1).collect::<String>()) } else { f.to_string() };
            format!(" {mark} {}", paint(&format!("@{shown}"), if i == 0 { ACCENT } else { TEXT }, color))
        })
        .collect();
    if found.len() > MAX_HINTS {
        lines.push(format!("   {}", paint(&trf("… {n} more, keep typing", &[("n", &(found.len() - MAX_HINTS).to_string())]), MUTED, color)));
    }
    lines
}

/// Command hints under the box for what is typed so far; the first one is what Tab picks.
pub fn command_hints(typed: &str, width: u16, color: bool) -> Vec<String> {
    let found = crate::commands::matching(typed);
    let mut lines: Vec<String> = found
        .iter()
        .take(MAX_HINTS)
        .enumerate()
        .map(|(i, (name, args, desc))| {
            let mark = if i == 0 { paint("›", ACCENT, color) } else { " ".into() };
            let head = format!("{name} {args}");
            let room = (width as usize).saturating_sub(22).max(10);
            let d = fit(&tr_dyn(desc), room);
            format!(" {mark} {} {}", paint(&format!("{head:<18}"), if i == 0 { ACCENT } else { TEXT }, color), paint(&d, MUTED, color))
        })
        .collect();
    if found.len() > MAX_HINTS {
        lines.push(format!("   {}", paint(&trf("… {n} more, keep typing", &[("n", &(found.len() - MAX_HINTS).to_string())]), MUTED, color)));
    }
    lines
}

// ---------- status bar ----------

/// Everything the status bar shows.
pub struct Bar<'a> {
    pub mood: Mood,
    pub tick: u32,
    /// "ready", "working", "done", …
    pub label: &'a str,
    pub model: &'a str,
    pub mode: &'a str,
    pub agents: [AgentState; 3],
    pub key: bool,
    pub docker: bool,
    pub status: Option<&'a Status>,
}

/// The structured status bar: segments separated by thin bars, wrapped to more lines
/// when the window is narrow (nothing is cut).
pub fn status_bar(b: &Bar, width: u16, color: bool) -> Vec<String> {
    let check = |ok: bool| if ok { ("✓", SUCCESS) } else { ("✗", RED) };
    let mut segs: Vec<(String, String)> = vec![];
    let face = mini_mascot(b.mood, b.tick);
    let label = tr_dyn(b.label);
    let label_painted = match b.mood {
        Mood::Work => shimmer(&label, b.tick, color),
        m => paint(&label, mood_color(m), color),
    };
    // Idle, the face breathes slowly (about 3 s), so the screen never looks frozen
    // (the owner's call: animations must stay alive after the first message).
    let face_c = if b.mood == Mood::Idle { pulse(PRIMARY, b.tick / 3) } else { mood_color(b.mood) };
    segs.push((format!("{face} {label}"), format!("{} {label_painted}", paint(face, face_c, color))));
    let kv = |k: &str, v: &str, c: Rgb| (format!("{k} {v}"), format!("{} {}", paint(k, MUTED, color), paint(v, c, color)));
    let max = (width as usize).saturating_sub(2).max(10);
    // The values speak for themselves: no "model" or "mode" labels.
    let model = fit(b.model, max);
    segs.push((model.clone(), paint(&model, TEXT, color)));
    let mode = tr_dyn(b.mode);
    segs.push((mode.clone(), paint(&mode, MUTED, color)));
    let dots: Vec<String> = b.agents.iter().map(|s| agent_dot(*s, b.tick, color)).collect();
    let marks: String = b.agents.iter().map(|s| agent_mark(*s)).collect();
    let agents = tr("agents");
    segs.push((format!("{agents} {marks}"), format!("{} {}", paint(agents, MUTED, color), dots.concat())));
    let (k, kc) = check(b.key);
    segs.push(kv("api", k, kc));
    let (d, dc) = check(b.docker);
    segs.push(kv("docker", d, dc));
    if let Some(s) = b.status {
        segs.push(kv(tr("turn"), &format!("{}/{}", s.turn, s.max_turns), TEXT));
        segs.push(kv(tr("round"), &format!("{}/{}", s.round, s.max_rounds), TEXT));
        let tokens = format!("{} {}", short_number(s.tokens), tr("tok"));
        segs.push((tokens.clone(), paint(&tokens, TEXT, color)));
        // "$0/$5": a whole-dollar budget without cents.
        let budget = if s.budget.fract() == 0.0 { format!("${}", s.budget as u64) } else { money(s.budget) };
        let cost = format!("{}/{budget}", money(s.cost));
        segs.push((cost.clone(), paint(&cost, TEXT, color)));
    }
    let sep_plain = " │ ";
    let sep = paint(sep_plain, PANEL, color);
    let mut lines = vec![];
    let (mut plain, mut painted) = (String::new(), String::new());
    for (p, c) in segs {
        if !plain.is_empty() && cols(&plain) + cols(sep_plain) + cols(&p) > max {
            lines.push(format!("  {painted}"));
            plain.clear();
            painted.clear();
        }
        if !plain.is_empty() {
            plain.push_str(sep_plain);
            painted.push_str(&sep);
        }
        plain.push_str(&p);
        painted.push_str(&c);
    }
    if !plain.is_empty() {
        lines.push(format!("  {painted}"));
    }
    // A thin rule keeps the status apart from the input and its hints.
    lines.insert(0, paint(&format!("  {}", "─".repeat(max)), PANEL, color));
    lines
}

// ---------- pickers and reports ----------

/// One entry of a menu: a readable title, a muted technical line, and short tags
/// such as `current` or `default`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub title: String,
    pub detail: String,
    pub tags: Vec<&'static str>,
}

/// Every WardCode menu (`/model`, `/resume`, …) is drawn by [`menu`] from this.
pub struct Menu<'a> {
    /// Shown upper-case in the header, e.g. "model · all agents".
    pub title: &'a str,
    /// What is chosen now, e.g. ("current", "openrouter/free").
    pub context: Option<(&'a str, String)>,
    pub items: &'a [MenuItem],
    pub selected: usize,
}

/// A `/model` entry: the model name without the "(free)" every entry has, then the
/// full id and context size (from the models.dev catalog) as the muted line.
pub fn model_item(id: &str, name: &str, context: Option<u64>, current: bool, default: bool) -> MenuItem {
    let title = name.strip_suffix(" (free)").unwrap_or(name).trim().to_string();
    let mut detail = id.to_string();
    if let Some(c) = context.filter(|c| *c > 0) {
        detail.push_str(&format!(" · {}", trf("{n} context", &[("n", &short_number(c))])));
    }
    let mut tags = Vec::new();
    if current {
        tags.push("current");
    }
    if default {
        tags.push("default");
    }
    MenuItem { title, detail, tags }
}

/// The items of the menu for a question of the Boss, like a question dialog: the
/// recommended option first and marked, then the others in their order, and "type my own
/// answer" last. Also the labels to send back, in the same order (none for the last item).
pub fn answer_menu(q: &wardcode_core::Question) -> (Vec<MenuItem>, Vec<String>) {
    let first = q.recommended.min(q.options.len().saturating_sub(1));
    let mut order: Vec<usize> = vec![first];
    order.extend((0..q.options.len()).filter(|i| *i != first));
    let mut items: Vec<MenuItem> = order
        .iter()
        .map(|&i| {
            let o = &q.options[i];
            let tags = if i == order[0] { vec!["recommended"] } else { vec![] };
            MenuItem { title: o.label.clone(), detail: o.description.clone(), tags }
        })
        .collect();
    items.push(MenuItem { title: "Other: type my own answer".into(), detail: String::new(), tags: vec![] });
    let labels = order.iter().map(|&i| q.options[i].label.clone()).collect();
    (items, labels)
}

/// Footer of every menu.
pub const MENU_KEYS: &str = "↑↓ navigate · enter select · esc back";

/// How many items a menu shows at once (each takes two lines or more).
const MENU_SHOWN: usize = 5;

/// The shared menu renderer: header with the current choice, two-line items (title,
/// then the muted id), the selected item on a tinted background with `›`, scroll
/// hints and the position, and one footer of keys. Long text wraps; nothing is cut.
pub fn menu(m: &Menu, width: u16, color: bool) -> String {
    let w = (width as usize).max(24);
    let room = w - 3;
    let n = m.items.len();
    let start = m.selected.saturating_sub(MENU_SHOWN - 1).min(n.saturating_sub(MENU_SHOWN));
    let end = (start + MENU_SHOWN).min(n);
    let mut out: Vec<String> = vec![section(&tr_dyn(m.title).to_uppercase(), color)];
    let current_listed = m.items.iter().any(|i| i.tags.contains(&"current"));
    if let Some((label, value)) = m.context.as_ref().filter(|_| !current_listed) {
        let (label, value) = (&tr_dyn(label), tr_dyn(value));
        let text = format!("{label} {value}");
        for l in wrap(&text, room) {
            let l = match l.strip_prefix(&format!("{label} ")) {
                Some(rest) => format!("{} {}", paint(label, MUTED, color), paint(rest, TEXT, color)),
                None => paint(&l, TEXT, color),
            };
            out.push(format!("   {l}"));
        }
    }
    if start > 0 {
        out.push(format!("   {}", paint(&trf("↑ {n} more", &[("n", &start.to_string())]), MUTED, color)));
    }
    for (i, item) in m.items.iter().enumerate().take(end).skip(start) {
        let chosen = i == m.selected;
        let title = tr_dyn(&item.title);
        let tags: Vec<String> = item.tags.iter().map(|t| tr_dyn(t)).collect();
        let head = if tags.is_empty() { title } else { format!("{title}  {}", tags.join(" · ")) };
        let title_lines = wrap(&head, room);
        let detail_lines = if item.detail.is_empty() { Vec::new() } else { wrap(&tr_dyn(&item.detail), room) };
        for (k, line) in title_lines.iter().chain(detail_lines.iter()).enumerate() {
            let is_title = k < title_lines.len();
            let mark = if chosen && k == 0 { "›" } else { " " };
            if chosen && color {
                // One highlighted band across the row; the id stays a little dimmer.
                let fg = if is_title { ACCENT } else { mix(ACCENT, MUTED, 0.5) };
                let pad = " ".repeat(room.saturating_sub(cols(line)));
                out.push(format!("{} {}", paint(mark, ACCENT, color), paint_on(&format!(" {line}{pad}"), fg, SELECT_BG, color)));
            } else if is_title {
                let painted = match line.split_once("  ") {
                    Some((t, tags)) if !item.tags.is_empty() && k == title_lines.len() - 1 => {
                        format!("{}  {}", paint(t, TEXT, color), paint(tags, ACCENT, color))
                    }
                    _ => paint(line, TEXT, color),
                };
                out.push(format!("{mark}  {painted}"));
            } else {
                out.push(format!("{mark}  {}", paint(line, MUTED, color)));
            }
        }
    }
    if end < n {
        out.push(format!("   {}", paint(&trf("↓ {n} more", &[("n", &(n - end).to_string())]), MUTED, color)));
    }
    let pos = if n == 0 { "0/0".to_string() } else { format!("{}/{n}", m.selected + 1) };
    for l in wrap(&format!("{pos}  {}", tr(MENU_KEYS)), w) {
        out.push(match l.strip_prefix(&pos) {
            Some(rest) => format!("{}{}", paint(&pos, TEXT, color), paint(rest, MUTED, color)),
            None => paint(&l, MUTED, color),
        });
    }
    out.join("\n")
}

/// A status as a small badge: colored background in color mode, `[LABEL]` in plain text.
/// Both are `label + 2` columns wide.
pub fn badge(label: &str, c: Rgb, color: bool) -> String {
    if color { paint_on(&format!(" {label} "), INK, c, true) } else { format!("[{label}]") }
}

/// The badge of a finished run.
pub fn outcome_badge(r: &StopReason) -> (&'static str, Rgb) {
    match r {
        // Each kind of ending has its own color: success green, "your turn" cyan (the
        // user's color), a plan from the Boss purple, a halt yellow, an error red.
        StopReason::Completed => ("DONE", SUCCESS),
        StopReason::Planned => ("PLANNED", BOSS),
        StopReason::Question => ("QUESTION", USER),
        StopReason::ProposedStart { .. } => ("READY?", BOSS),
        StopReason::Stopped => ("STOPPED", YELLOW),
        StopReason::Stuck { .. } => ("STUCK", YELLOW),
        StopReason::RoundsLimit { .. } | StopReason::MaxTurns | StopReason::Budget | StopReason::DailyLimit { .. } => {
            ("LIMIT", YELLOW)
        }
        StopReason::Error(_) => ("ERROR", RED),
    }
}

/// What to do after a run, when the reason text does not already say it.
pub fn next_step(r: &StopReason) -> Option<&'static str> {
    match r {
        StopReason::Completed => Some("look at the project folder · /review for one more security pass"),
        StopReason::Planned | StopReason::Question | StopReason::DailyLimit { .. } => None,
        StopReason::ProposedStart { .. } => None,
        StopReason::Stopped | StopReason::MaxTurns => Some("type a message to continue, or /new for a new session"),
        StopReason::RoundsLimit { .. } => Some("type advice for the team to continue, or /undo the last task"),
        StopReason::Stuck { .. } => Some("tell the Boss what to try differently, or /undo"),
        StopReason::Budget => Some("raise the limit: wardcode settings set budget_usd 10, then type to continue"),
        StopReason::Error(_) => Some("type a message to try again · /logs shows what happened"),
    }
}

/// Why a run ended, in the interface language (the core's own text is English).
pub fn reason_text(r: &StopReason) -> String {
    match r {
        StopReason::Completed => tr("All tasks accepted. The project is done.").into(),
        StopReason::Planned => tr("The plan is ready. Read the tasks, then press Enter to start the team (or type changes for the Boss).").into(),
        StopReason::Question => tr("The Boss has a question (see the chat). Type your answer and the team continues.").into(),
        StopReason::ProposedStart { summary } => trf("The Boss understood this: {summary}", &[("summary", summary)]),
        StopReason::Stuck { task_id, reason } => {
            trf("Stopped: the team is stuck on task {task} ({reason}).", &[("task", &task_id.to_string()), ("reason", &tr_dyn(reason))])
        }
        StopReason::RoundsLimit { task_id } => trf("Stopped: task {task} reached the rounds limit (D-014).", &[("task", &task_id.to_string())]),
        StopReason::Budget => tr("Stopped: the API budget is used up (D-014).").into(),
        StopReason::DailyLimit { provider } => match provider.as_str() {
            "openrouter" => tr("Stopped: the OpenRouter daily request limit is reached. Top up OpenRouter with $10 to get 1000 free requests per day (D-016), or connect Groq as a backup (/connect).").into(),
            "groq" => tr("Stopped: the Groq daily limit for this model is reached (Groq counts requests and tokens per day). Try again later, or connect OpenRouter as a backup (/connect).").into(),
            other => trf("Stopped: the {provider} daily limit is reached. Try again later or connect another provider.", &[("provider", other)]),
        },
        StopReason::MaxTurns => tr("Stopped: the turn limit for this run is reached.").into(),
        StopReason::Stopped => tr("Stopped by the user.").into(),
        StopReason::Error(e) => trf("Stopped because of an error: {error}", &[("error", e)]),
    }
}

/// Width of the label column in the report ("requests  3").
const REPORT_LABEL: usize = 10;
/// A row of the report that is a thin line between its sections.
const DIVIDER: &str = "\u{1}";

/// The final report: a header with the status badge, the reason, aligned rows for
/// A length of time as the owner reads it: "2 h 11 m", "9 m 51 s", "14 s".
pub fn duration(secs: u64) -> String {
    match secs {
        s if s >= 3600 => format!("{} {} {} {}", s / 3600, tr("h"), (s % 3600) / 60, tr("m")),
        s if s >= 60 => format!("{} {} {} {}", s / 60, tr("m"), s % 60, tr("s")),
        s => format!("{s} {}", tr("s")),
    }
}

/// Where the run's time went, shown only when there is something to say.
///
/// The whole point is that a slow run explains itself: before this, working out that
/// 1222 s of a 99-minute run went to one model that had gone quiet meant reading the
/// database by hand.
pub fn time_line(t: &wardcode_core::Spent) -> Option<String> {
    if t.total_secs == 0 {
        return None;
    }
    let mut parts = vec![duration(t.total_secs)];
    for (secs, name) in [(t.model_secs, "in the model"), (t.tool_secs, "in tools"), (t.wait_secs, "in pauses")] {
        if secs > 0 {
            parts.push(format!("{} {}", duration(secs), tr(name)));
        }
    }
    Some(parts.join(" · "))
}

/// tasks, findings, requests, tokens and cost, and the next step. Long text wraps.
pub fn report_box(r: &Report, st: Style) -> String {
    let c = st.color;
    // One column short of the window: a line exactly as wide as the terminal makes some
    // terminals wrap it, and the right border lands on the next line.
    let w = (st.width as usize).saturating_sub(1).clamp(30, 100);
    let inner = w - 4;
    let (label, bc) = outcome_badge(&r.reason);
    let label = tr_dyn(label);
    // The frame takes a shade of the status color: a report never looks like a message.
    let frame = mix(bc, PANEL, 0.55);
    let border = |s: &str| paint(s, frame, c);
    // "╭─ " + title + " " + dashes + " " + badge + " ─╮" is exactly `w` columns.
    let full = tr("WardCode report");
    let title = if w > 10 + cols(full) + cols(&label) { full } else { tr("report") };
    let dashes = w.saturating_sub(10 + cols(title) + cols(&label));
    let mut out = vec![format!(
        "{}{}{}{}{}",
        border("╭─ "),
        paint(title, PRIMARY, c),
        border(&format!(" {} ", "─".repeat(dashes))),
        badge(&label, bc, c),
        border(" ─╮")
    )];
    // (label column, value, value color); the label column is muted.
    let mut rows: Vec<(String, String, Rgb)> = Vec::new();
    let reason_c = if matches!(r.reason, StopReason::Error(_)) { RED } else { TEXT };
    for l in wrap(&reason_text(&r.reason), inner) {
        rows.push((String::new(), l, reason_c));
    }
    rows.push((DIVIDER.to_string(), String::new(), TEXT));
    let field = |rows: &mut Vec<(String, String, Rgb)>, name: &str, value: &str, vc: Rgb| {
        let name = tr_dyn(name);
        for (i, l) in wrap(&tr_dyn(value), inner - REPORT_LABEL).into_iter().enumerate() {
            let head = if i == 0 { format!("{name:<REPORT_LABEL$}") } else { " ".repeat(REPORT_LABEL) };
            rows.push((head, l, vc));
        }
    };
    if !r.open_findings.is_empty() {
        field(&mut rows, "findings", &trf("{n} open", &[("n", &r.open_findings.len().to_string())]), RED);
        for (id, title) in &r.open_findings {
            field(&mut rows, "", &format!("#{id} {title}"), MUTED);
        }
    }
    let stuck = match &r.reason {
        StopReason::Stuck { task_id, .. } => Some(*task_id),
        _ => None,
    };
    if r.tasks.is_empty() {
        field(&mut rows, "tasks", "no plan yet", MUTED);
    } else {
        let accepted = r.tasks.iter().filter(|t| t.status == "accepted").count();
        field(&mut rows, "tasks", &trf("{done}/{all} accepted", &[("done", &accepted.to_string()), ("all", &r.tasks.len().to_string())]), TEXT);
        for t in &r.tasks {
            let is_stuck = stuck == Some(t.id) && t.status != "accepted";
            let icon = match t.status.as_str() {
                "accepted" => "✓",
                _ if is_stuck => "✗",
                "submitted" => "◐",
                _ => "○",
            };
            let tail = if is_stuck { format!(" · {}", tr("stuck")) } else { String::new() };
            let tc = match t.status.as_str() {
                "accepted" => mix(SUCCESS, MUTED, 0.35),
                _ if is_stuck => RED,
                _ => MUTED,
            };
            field(&mut rows, "", &format!("{icon} #{} {} · {}{tail}", t.id, t.title, plural(t.rounds, "round", "rounds")), tc);
        }
    }
    // The numbers get a section of their own.
    rows.push((DIVIDER.to_string(), String::new(), TEXT));
    let spent = format!("{} · {} {} · {}", plural(r.requests as u32, "request", "requests"), short_number(r.tokens), tr("tokens"), money(r.cost));
    field(&mut rows, "spent", &spent, TEXT);
    if let Some(time) = time_line(&r.time) {
        field(&mut rows, "time", &time, TEXT);
    }
    if let Some(next) = next_step(&r.reason) {
        rows.push((DIVIDER.to_string(), String::new(), TEXT));
        field(&mut rows, "next", next, ACCENT);
    }
    for (head, value, vc) in rows {
        if head == DIVIDER {
            out.push(border(&format!("├{}┤", "─".repeat(w - 2))));
            continue;
        }
        let pad = " ".repeat(inner.saturating_sub(cols(&head) + cols(&value)));
        out.push(format!(
            "{} {}{}{pad} {}",
            border("│"),
            paint(&head, MUTED, c),
            paint(&value, vc, c),
            border("│")
        ));
    }
    out.push(border(&format!("╰{}╯", "─".repeat(w - 2))));
    out.join("\n") + "\n"
}

// ---------- command output: one look for all ----------

/// `/help`.
/// `/help` groups, in this order; a command not listed here goes to "other".
pub const HELP_GROUPS: [(&str, &[&str]); 5] = [
    ("the team", &["/plan", "/status", "/agent", "/agents", "/review", "/stop"]),
    ("the code", &["/diff", "/test", "/rewind", "/undo", "/push", "/pr", "/logs"]),
    ("the project", &["/rules", "/memory", "/skills", "/budget"]),
    ("setup", &["/connect", "/model", "/language"]),
    ("session", &["/new", "/clear", "/resume", "/help", "/exit"]),
];

/// One row of [`crate::commands::COMMANDS`]: name, arguments, description, command.
type CommandRow = (&'static str, &'static str, &'static str, crate::commands::Command);

/// The command column of `/help`: commands with longer arguments put their text below.
const HELP_COL: usize = 18;

pub fn help_text(st: Style) -> String {
    let c = st.color;
    let all = crate::commands::COMMANDS;
    let room = (st.width as usize).saturating_sub(HELP_COL + 3).max(20);
    let mut groups: Vec<(&str, Vec<&CommandRow>)> = HELP_GROUPS
        .iter()
        .map(|(title, names)| (*title, names.iter().filter_map(|n| all.iter().find(|x| x.0 == *n)).collect()))
        .collect();
    let other: Vec<_> = all.iter().filter(|x| !HELP_GROUPS.iter().any(|(_, n)| n.contains(&x.0))).collect();
    if !other.is_empty() {
        groups.push(("other", other));
    }
    let mut s = String::new();
    for (i, (title, cmds)) in groups.iter().enumerate() {
        if i > 0 {
            s.push('\n');
        }
        s.push_str(&section(title, c));
        for (name, args, desc, _) in cmds {
            let head = if args.is_empty() { name.to_string() } else { format!("{name} {args}") };
            let lines = wrap(&tr_dyn(desc), room);
            if head.chars().count() < HELP_COL {
                s.push_str(&format!("\n  {}{}", paint(&format!("{head:<HELP_COL$}"), TEXT, c), paint(&lines[0], MUTED, c)));
            } else {
                // Too long for the column: the text starts on the next line, still aligned.
                s.push_str(&format!("\n  {}", paint(&head, TEXT, c)));
                s.push_str(&format!("\n  {}{}", " ".repeat(HELP_COL), paint(&lines[0], MUTED, c)));
            }
            for l in &lines[1..] {
                s.push_str(&format!("\n  {}{}", " ".repeat(HELP_COL), paint(l, MUTED, c)));
            }
        }
    }
    s.push('\n');
    s.push_str(&info_line("Anything else you type goes to the team chat. Tab completes a command.", st.width, c));
    s
}

/// How many patch lines `/diff` prints before it says how many are left.
pub const DIFF_LINES: usize = 200;

/// `/diff`: changed files with +/− counts, then the changes themselves (added lines
/// cyan, removed red, file headers purple). Long lines wrap; after `max_lines`
/// patch lines the rest is counted, not printed.
pub fn diff_text(title: &str, d: &wardcode_git::Diff, max_lines: usize, st: Style) -> String {
    let c = st.color;
    let mut s = section(title, c);
    if d.files.is_empty() {
        s.push_str(&format!("\n  {}", paint(tr("no changes"), MUTED, c)));
        return s;
    }
    let added: u32 = d.files.iter().filter_map(|f| f.added).sum();
    let removed: u32 = d.files.iter().filter_map(|f| f.removed).sum();
    let n = d.files.len();
    s.push_str(&format!(
        "\n  {}  {} {}",
        paint(&plural(n as u32, "file", "files"), TEXT, c),
        paint(&format!("+{added}"), GREEN, c),
        paint(&format!("−{removed}"), RED, c)
    ));
    let room = (st.width as usize).saturating_sub(4).max(20);
    for f in &d.files {
        let counts = match (f.added, f.removed) {
            (Some(a), Some(r)) => format!("{} {}", paint(&format!("+{a}"), GREEN, c), paint(&format!("−{r}"), RED, c)),
            _ => paint(tr("binary"), MUTED, c),
        };
        let path = wrap(&f.path, room.saturating_sub(12)).join("\n    ");
        s.push_str(&format!("\n  {} {}  {counts}", paint("●", PANEL, c), paint(&path, TEXT, c)));
    }
    // The patch, without git's technical header lines.
    let lines: Vec<&str> = d
        .patch
        .lines()
        .filter(|l| {
            !(l.starts_with("index ")
                || l.starts_with("--- ")
                || l.starts_with("+++ ")
                || l.starts_with("new file mode")
                || l.starts_with("deleted file mode")
                || l.starts_with("similarity index"))
        })
        .collect();
    let width = (st.width as usize).saturating_sub(2).max(20);
    for l in lines.iter().take(max_lines) {
        let (text, color) = if let Some(rest) = l.strip_prefix("diff --git a/") {
            let name = rest.split(" b/").next().unwrap_or(rest);
            s.push('\n');
            s.push_str(&section(name, c));
            continue;
        } else if l.starts_with("@@") {
            (l.to_string(), MUTED)
        } else if l.starts_with('+') {
            (l.to_string(), GREEN)
        } else if l.starts_with('-') {
            (l.to_string(), RED)
        } else {
            (l.to_string(), TEXT)
        };
        for (i, part) in wrap(&text, width).iter().enumerate() {
            let lead = if i == 0 { "  " } else { "   " };
            s.push_str(&format!("\n{lead}{}", paint(part, color, c)));
        }
    }
    if lines.len() > max_lines {
        s.push('\n');
        s.push_str(&info_line(
            &trf("{n} more lines not shown. /diff <task> shows one task.", &[("n", &(lines.len() - max_lines).to_string())]),
            st.width,
            c,
        ));
    }
    s
}

/// `/memory`: the project notes. Notes over the limits are shown dimmed: the agents
/// do not get them.
pub fn memory_text(notes: &[wardcode_store::StoredNote], st: Style) -> String {
    let c = st.color;
    let n = notes.len();
    let mut s = section(&format!("{} · {}", tr("memory"), plural(n as u32, "note", "notes")), c);
    if notes.is_empty() {
        s.push_str(&format!("\n  {}", paint(tr("no notes yet"), MUTED, c)));
        s.push('\n');
        s.push_str(&info_line(
            "The Boss saves the architecture, decisions and mistakes here while the team works.",
            st.width,
            c,
        ));
        return s;
    }
    let used: Vec<i64> = wardcode_core::memory::recent_notes(notes).iter().map(|n| n.id).collect();
    let room = (st.width as usize).saturating_sub(2).max(20);
    for note in notes {
        let on = used.contains(&note.id);
        let kind_c = match note.kind.as_str() {
            "architecture" => PRIMARY,
            "decision" => CYAN,
            _ => YELLOW,
        };
        let text = if on { note.text.clone() } else { format!("{} ({})", note.text, tr("not sent: over the limit")) };
        s.push_str(&format!(
            "\n  {} {}",
            paint(&format!("#{}", note.id), MUTED, c),
            paint(&tr_dyn(&note.kind), if on { kind_c } else { MUTED }, c)
        ));
        for l in wrap(&text, room.saturating_sub(2)) {
            s.push_str(&format!("\n    {}", paint(&l, if on { TEXT } else { MUTED }, c)));
        }
    }
    s.push('\n');
    s.push_str(&info_line("Every agent gets these notes in each request. /memory forget <n> deletes one.", st.width, c));
    s
}

/// `/skills`: installed skills for all projects and for this project.
pub fn skills_text(
    global: &[wardcode_core::skills::InstalledSkill],
    project: &[wardcode_core::skills::InstalledSkill],
    st: Style,
) -> String {
    let c = st.color;
    let mut s = section("skills", c);
    let room = (st.width as usize).saturating_sub(4).max(20);
    for (title, list) in [("all projects", global), ("this project", project)] {
        s.push_str(&format!("\n  {}", paint(tr(title), MUTED, c)));
        if list.is_empty() {
            s.push_str(&format!("\n    {}", paint(tr("none"), MUTED, c)));
        }
        for k in list {
            let (dot, dc) = if k.enabled { ("●", SUCCESS) } else { ("○", MUTED) };
            let short: String = k.commit.chars().take(7).collect();
            let state = if k.enabled { String::new() } else { format!(" · {}", tr("off")) };
            s.push_str(&format!(
                "\n  {} {}  {}",
                paint(dot, dc, c),
                paint(&k.name, if k.enabled { TEXT } else { MUTED }, c),
                paint(&format!("{}@{short}{state}", k.source), MUTED, c)
            ));
            for l in wrap(&k.description, room) {
                s.push_str(&format!("\n    {}", paint(&l, MUTED, c)));
            }
        }
    }
    s.push('\n');
    s.push_str(&info_line(
        "/skills add owner/repo[/path] installs from GitHub · /skills off|on|remove <name>",
        st.width,
        c,
    ));
    s
}

/// What a downloaded repository offers, shown before the owner decides to install.
pub fn skills_preview(f: &wardcode_core::skills::Fetched, st: Style) -> String {
    let c = st.color;
    let short: String = f.commit.chars().take(7).collect();
    let n = f.skills.len();
    let mut s = section(&format!("{} · {} @ {short}", f.source.label, plural(n as u32, "skill", "skills")), c);
    let room = (st.width as usize).saturating_sub(4).max(20);
    for k in &f.skills {
        s.push_str(&format!(
            "\n  {} {}  {}",
            paint("●", ACCENT, c),
            paint(&k.name, TEXT, c),
            paint(&format!("{} · {} KB", plural(k.files as u32, "file", "files"), k.bytes.div_ceil(1024)), MUTED, c)
        ));
        for l in k.head.lines().flat_map(|l| wrap(l, room)) {
            s.push_str(&format!("\n    {}", paint(&l, MUTED, c)));
        }
    }
    s.push('\n');
    s.push_str(&warn_line(
        "Skills are text from the internet that goes into the agents' instructions. Read them before installing.",
        st.width,
        c,
    ));
    s
}

/// `/rules`: the owner's `WARDCODE.md`, or how to write one.
pub fn rules_text(path: &str, rules: Option<&wardcode_core::rules::Rules>, st: Style) -> String {
    let c = st.color;
    let mut s = section("rules · WARDCODE.md", c);
    s.push('\n');
    s.push_str(&row("file", path, st.width, c));
    let room = (st.width as usize).saturating_sub(2).max(20);
    match rules {
        Some(r) => {
            for l in r.text.lines().flat_map(|l| wrap(l, room)) {
                s.push_str(&format!("\n  {}", paint(&l, TEXT, c)));
            }
            s.push('\n');
            s.push_str(&info_line("Every agent gets these rules in each request; agents cannot change the file.", st.width, c));
            if r.truncated {
                s.push('\n');
                s.push_str(&warn_line("The file is longer than 8 KB: the agents get only the first 8 KB.", st.width, c));
            }
        }
        None => {
            s.push_str(&format!("\n  {}", paint(tr("no rules yet"), MUTED, c)));
            s.push('\n');
            s.push_str(&info_line(
                "Create this file with one rule per line, e.g. \"- Python 3.12, only the standard library\". \
                 Every agent will follow it, and no agent can change it.",
                st.width,
                c,
            ));
        }
    }
    s
}

/// What each agent is for (D-005) and what it may do (D-020).
const AGENT_ABOUT: [(Role, &str, &str); 3] = [
    (Role::Boss, "Strict lead: writes the plan, approves tests, accepts or returns work.", "read only"),
    (Role::Worker, "The only one who writes the project's code.", "the whole project"),
    (Role::Security, "White-hat hacker: attacks the result and reports findings.", "only security-reports/"),
];

/// `/agents`.
pub fn agents_text(models: &RoleModels, states: [AgentState; 3], st: Style) -> String {
    let mut parts = vec![];
    for (i, (role, about, writes)) in AGENT_ABOUT.iter().enumerate() {
        let model = match role {
            Role::Boss => &models.boss,
            Role::Worker => &models.worker,
            Role::Security => &models.security,
        };
        let mut s = format!(
            "{} {}",
            agent_dot(states[i], 0, st.color),
            paint(author_name(role.id()), author_color(role.id()), st.color)
        );
        s.push('\n');
        s.push_str(&row("about", about, st.width, st.color));
        s.push('\n');
        s.push_str(&row("model", &display_model(model), st.width, st.color));
        s.push('\n');
        s.push_str(&row("writes", writes, st.width, st.color));
        s.push('\n');
        s.push_str(&row_colored("tools", &wardcode_core::tool_names(*role).join(" · "), MUTED, st.width, st.color));
        parts.push(s);
    }
    format!("{}\n{}", section("agents", st.color), parts.join("\n"))
}

/// What `/status` shows.
pub struct StatusView<'a> {
    pub name: &'a str,
    pub path: &'a str,
    pub running: bool,
    pub models: &'a RoleModels,
    pub agents: [AgentState; 3],
    pub status: Option<&'a Status>,
    pub tasks: &'a [StoredTask],
    pub findings: &'a [StoredFinding],
    pub tick: u32,
}

/// `/status`.
pub fn status_text(v: &StatusView, st: Style) -> String {
    let c = st.color;
    let mut s = section("status", c);
    s.push('\n');
    s.push_str(&row("session", v.name, st.width, c));
    s.push('\n');
    s.push_str(&row("folder", v.path, st.width, c));
    s.push('\n');
    s.push_str(&row("team", if v.running { "working" } else { "stopped" }, st.width, c));
    if let Some(x) = v.status {
        s.push('\n');
        s.push_str(&row(
            "progress",
            &trf(
                "turn {turn}/{turns} · round {round}/{rounds} · {tokens} tokens · {cost} of {budget}",
                &[
                    ("turn", &x.turn.to_string()),
                    ("turns", &x.max_turns.to_string()),
                    ("round", &x.round.to_string()),
                    ("rounds", &x.max_rounds.to_string()),
                    ("tokens", &short_number(x.tokens)),
                    ("cost", &money(x.cost)),
                    ("budget", &money(x.budget)),
                ],
            ),
            st.width,
            c,
        ));
    }
    s.push_str(&format!("\n{}", section("agents", c)));
    let m = v.models;
    for (i, (role, model)) in [(Role::Boss, &m.boss), (Role::Worker, &m.worker), (Role::Security, &m.security)].into_iter().enumerate() {
        s.push('\n');
        s.push_str(&agent_line(role, model, v.agents[i], v.tick, st.width, c));
    }
    let done = v.tasks.iter().filter(|t| t.status == "accepted").count();
    s.push_str(&format!("\n{}", section(&format!("{} {done}/{}", tr("tasks"), v.tasks.len()), c)));
    if v.tasks.is_empty() {
        s.push_str(&format!("\n  {}", paint(tr("no plan yet"), MUTED, c)));
    }
    for t in v.tasks {
        let (mark, mc) = match t.status.as_str() {
            "accepted" => ("✓", SUCCESS),
            "submitted" => ("◐", ACCENT),
            _ => ("○", MUTED),
        };
        let rounds = if t.rounds > 0 { format!(" · {}", plural(t.rounds as u32, "round", "rounds")) } else { String::new() };
        s.push_str(&format!(
            "\n  {} {} {}",
            paint(mark, mc, c),
            paint(&format!("#{} {}", t.id, t.title), TEXT, c),
            paint(&format!("{} · {}{rounds}", crate::i18n::task_status(&t.status), if t.hard { tr("hard") } else { tr("easy") }), MUTED, c)
        ));
    }
    let open: Vec<&StoredFinding> = v.findings.iter().filter(|f| f.status == "open").collect();
    s.push_str(&format!("\n{}", section(&format!("{} {}", tr("findings"), trf("{n} open", &[("n", &open.len().to_string())])), c)));
    if open.is_empty() {
        s.push_str(&format!("\n  {}", paint(tr("nothing open"), MUTED, c)));
    }
    for f in open {
        s.push_str(&format!("\n  {} {}", paint("✗", RED, c), paint(&format!("#{} {}", f.id, f.title), TEXT, c)));
    }
    s
}

/// `/logs`: the last `n` stored chat entries, drawn like the live chat.
pub fn logs_text(messages: &[StoredMessage], n: usize, st: Style) -> String {
    let start = messages.len().saturating_sub(n);
    let mut s = section(
        &trf("logs · last {n} of {all}", &[("n", &(messages.len() - start).to_string()), ("all", &messages.len().to_string())]),
        st.color,
    );
    if messages.is_empty() {
        s.push_str(&format!("\n  {}", paint(tr("nothing yet"), MUTED, st.color)));
    }
    for m in &messages[start..] {
        let event = match m.kind.as_str() {
            "tool" => {
                // Stored as `name(args) ⇒ result`; shown like the live chat.
                let (verb, summary) = wardcode_core::display::stored_tool_view(&m.content);
                Event::Tool { author: m.author.clone(), name: verb, detail: summary }
            }
            "notice" => Event::Notice(m.content.clone()),
            "note" => Event::Note(m.content.clone()),
            _ => Event::Chat { author: m.author.clone(), text: m.content.clone() },
        };
        s.push('\n');
        s.push_str(&format_event(&event, st));
    }
    s
}

/// `/budget`: per run and in total. `live` is the run going on right now, if any.
pub fn budget_text(runs: &[StoredRun], live: Option<&Status>, budget_usd: f64, now: i64, st: Style) -> String {
    let c = st.color;
    let mut s = section("budget", c);
    s.push('\n');
    s.push_str(&row("limit", &trf("{money} per run (wardcode settings set budget_usd …)", &[("money", &format!("${budget_usd:.2}"))]), st.width, c));
    if let Some(x) = live {
        s.push('\n');
        s.push_str(&row(
            "now",
            &format!("{} · {} {} · ${:.4}", plural(x.requests as u32, "request", "requests"), short_number(x.tokens), tr("tokens"), x.cost),
            st.width,
            c,
        ));
    }
    s.push_str(&format!("\n{}", section("runs", c)));
    if runs.is_empty() {
        s.push_str(&format!("\n  {}", paint(tr("no runs yet"), MUTED, c)));
    }
    for r in runs {
        let reason = tr_dyn(r.stop_reason.as_deref().unwrap_or("running"));
        s.push_str(&format!(
            "\n  {} {}  {}",
            paint(&format!("#{:<3}", r.id), MUTED, c),
            paint(&format!("{:>4} req · {:>6} tok · ${:.4}", r.requests, short_number(r.tokens as u64), r.cost), TEXT, c),
            paint(&format!("{reason} · {}", ago(now - r.started_at)), MUTED, c)
        ));
    }
    let (req, tok, cost) = runs.iter().fold((0i64, 0i64, 0f64), |a, r| (a.0 + r.requests, a.1 + r.tokens, a.2 + r.cost));
    s.push('\n');
    s.push_str(&row("total", &format!("{} · {} {} · ${cost:.4}", plural(req as u32, "request", "requests"), short_number(tok as u64), tr("tokens")), st.width, c));
    s
}

/// `/test`: the command, the verdict and the end of the output.
pub fn test_text(command: &str, r: &ExecResult, st: Style) -> String {
    let c = st.color;
    let mut s = section("tests", c);
    s.push('\n');
    s.push_str(&row("command", command, st.width, c));
    s.push('\n');
    let verdict = if r.success() {
        ok_line("passed", st.width, c)
    } else if r.timed_out {
        error_block("E-TEST", "timed out", Some(&r.stderr), Some("make the tests faster or split them"), st.width, c)
    } else {
        error_block("E-TEST", &trf("failed with exit code {code}", &[("code", &r.exit_code.to_string())]), None, Some("ask the team to fix it, or /review"), st.width, c)
    };
    s.push_str(&verdict);
    let output = format!("{}\n{}", r.stdout.trim_end(), r.stderr.trim_end());
    let lines: Vec<&str> = output.trim().lines().collect();
    let tail = &lines[lines.len().saturating_sub(15)..];
    for l in tail {
        s.push_str(&format!("\n  {}", paint(l, MUTED, c)));
    }
    s
}
