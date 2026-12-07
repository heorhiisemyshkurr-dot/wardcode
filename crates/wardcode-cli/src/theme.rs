//! WardCode colors (owner, 2026-11-21): a dark terminal where purple is the accent,
//! not the color of every word. Palette: background · panel · purple · accent · cyan · muted.
//! Plain text stays neutral; green marks success, yellow warnings; red is used only for errors.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Brand purple: logo, focused borders, the active agent.
pub const PRIMARY: Rgb = Rgb(0xB0, 0x26, 0xFF);
/// Magenta accent: the prompt and selections.
pub const ACCENT: Rgb = Rgb(0xE0, 0x40, 0xFB);
/// The user's color (and links); success is [`SUCCESS`].
pub const CYAN: Rgb = Rgb(0x22, 0xD3, 0xEE);
/// Warnings (▲): what is missing but not broken, e.g. no API key yet.
pub const YELLOW: Rgb = Rgb(0xFB, 0xBF, 0x24);
/// Errors only.
pub const RED: Rgb = Rgb(0xF8, 0x71, 0x71);
/// Normal text: neutral light grey.
pub const TEXT: Rgb = Rgb(0xE4, 0xE4, 0xE7);
/// Secondary text and labels.
pub const MUTED: Rgb = Rgb(0x8B, 0x8B, 0x96);
/// Thin lines and idle borders.
pub const PANEL: Rgb = Rgb(0x45, 0x45, 0x52);
/// Old name of [`MUTED`].
pub const DIM: Rgb = MUTED;
// Who wrote a message (owner, 2026-11-24): Boss purple, the user cyan, the agents green,
// the system muted grey. Each author also has its own mark and name, never color alone.
/// The Boss: a light purple, readable as text on a dark background.
pub const BOSS: Rgb = Rgb(0xC0, 0x84, 0xFC);
/// The user.
pub const USER: Rgb = CYAN;
/// The Worker.
pub const WORKER: Rgb = Rgb(0x4A, 0xDE, 0x80);
/// The Security agent: a lime green, the same family as the Worker but told apart.
pub const SECURITY: Rgb = Rgb(0xA3, 0xE6, 0x35);
/// System lines.
pub const SYSTEM: Rgb = MUTED;
/// A finished, successful run.
pub const SUCCESS: Rgb = WORKER;

/// Wrap `s` in a 24-bit foreground color, or return it as is.
pub fn paint(s: &str, c: Rgb, color: bool) -> String {
    if !color || s.is_empty() {
        return s.to_string();
    }
    format!("\x1b[38;2;{};{};{}m{s}\x1b[0m", c.0, c.1, c.2)
}

/// Added lines of a code change, on a dark green band.
pub const GREEN: Rgb = Rgb(0x4A, 0xDE, 0x80);
pub const GREEN_BG: Rgb = Rgb(0x0F, 0x2A, 0x1A);
/// Removed lines of a code change, on a dark red band.
pub const RED_BG: Rgb = Rgb(0x34, 0x14, 0x18);

/// Dark text on a colored status badge (DONE, ERROR, …).
pub const INK: Rgb = Rgb(0x0B, 0x0B, 0x10);

/// Background of the selected menu row: a dark purple tint, quiet but clear.
pub const SELECT_BG: Rgb = Rgb(0x2E, 0x1A, 0x47);

/// Foreground `fg` on background `bg` for a whole line, or `s` as is.
pub fn paint_on(s: &str, fg: Rgb, bg: Rgb, color: bool) -> String {
    if !color || s.is_empty() {
        return s.to_string();
    }
    format!("\x1b[38;2;{};{};{};48;2;{};{};{}m{s}\x1b[0m", fg.0, fg.1, fg.2, bg.0, bg.1, bg.2)
}

/// Logo shimmer highlight.
pub const WHITE: Rgb = Rgb(0xFF, 0xFF, 0xFF);

/// Blend `a` toward `b`; `t` is clamped to 0..=1.
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Rgb(ch(a.0, b.0), ch(a.1, b.1), ch(a.2, b.2))
}

/// `c` breathing toward [`PANEL`] and back about once a second (80 ms ticks):
/// a smooth way to show that something is working.
pub fn pulse(c: Rgb, tick: u32) -> Rgb {
    let phase = (tick % 14) as f32 / 14.0 * std::f32::consts::TAU;
    mix(c, PANEL, (1.0 - phase.cos()) * 0.3)
}
