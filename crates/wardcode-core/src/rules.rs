//! Project rules: `WARDCODE.md` in the project folder, written by the owner and given
//! to every agent. Agents may read it but never change it (the sandbox enforces that).

use std::path::Path;

pub use wardcode_sandbox::RULES_FILE;

/// Only this much of `WARDCODE.md` is used: the rules go into every model request.
pub const RULES_LIMIT: usize = 8 * 1024;

/// The owner's rules as the agents get them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    pub text: String,
    /// The file was longer than [`RULES_LIMIT`] and was shortened.
    pub truncated: bool,
}

/// Read `WARDCODE.md` from `dir`. `Ok(None)` when there is no file or it is empty.
pub fn read_rules(dir: &Path) -> Result<Option<Rules>, String> {
    let path = dir.join(RULES_FILE);
    if !path.is_file() {
        return Ok(None);
    }
    let raw = std::fs::read(&path).map_err(|e| format!("cannot read {RULES_FILE}: {e}"))?;
    let text = String::from_utf8_lossy(&raw);
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.len() <= RULES_LIMIT {
        return Ok(Some(Rules { text: text.to_string(), truncated: false }));
    }
    // Cut at a character boundary, then at the last full line.
    let mut end = RULES_LIMIT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = &text[..end];
    let head = head.rfind('\n').map(|i| &head[..i]).unwrap_or(head);
    Ok(Some(Rules { text: head.trim_end().to_string(), truncated: true }))
}

/// The part of an agent's system prompt that carries the rules.
pub fn rules_prompt(rules: &Rules) -> String {
    format!(
        "PROJECT RULES (from {RULES_FILE}, written by the project owner; they override your \
         defaults; follow them in every action; you cannot change this file):\n{}",
        rules.text
    )
}
