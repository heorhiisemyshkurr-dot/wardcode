//! Project memory (D-030): short notes the Boss saves with `remember` so the team
//! keeps its architecture, decisions and mistakes between runs.

use wardcode_store::StoredNote;

/// The kinds of notes, as the `remember` tool accepts them.
pub const NOTE_KINDS: [&str; 3] = ["architecture", "decision", "mistake"];

/// At most this many of the newest notes go into each request…
pub const MEMORY_NOTES: usize = 40;
/// …and at most this many bytes of them.
pub const MEMORY_LIMIT: usize = 4 * 1024;
/// One note stays short.
pub const NOTE_MAX_CHARS: usize = 500;

/// Check a note before saving it; returns the cleaned kind and text.
pub fn validate_note(kind: &str, text: &str) -> Result<(String, String), String> {
    let kind = kind.trim().to_lowercase();
    if !NOTE_KINDS.contains(&kind.as_str()) {
        return Err(format!("kind must be one of: {}", NOTE_KINDS.join(", ")));
    }
    let text = text.trim();
    if text.is_empty() {
        return Err("the note is empty".into());
    }
    if text.chars().count() > NOTE_MAX_CHARS {
        return Err(format!("keep notes short: at most {NOTE_MAX_CHARS} characters"));
    }
    Ok((kind, text.to_string()))
}

/// The notes that fit the limits: the newest ones, shown oldest first.
pub fn recent_notes(notes: &[StoredNote]) -> Vec<&StoredNote> {
    let mut picked = Vec::new();
    let mut bytes = 0;
    for n in notes.iter().rev().take(MEMORY_NOTES) {
        let line = note_line(n);
        if bytes + line.len() > MEMORY_LIMIT {
            break;
        }
        bytes += line.len() + 1;
        picked.push(n);
    }
    picked.reverse();
    picked
}

fn note_line(n: &StoredNote) -> String {
    format!("#{} [{}] {}", n.id, n.kind, n.text)
}

/// The part of an agent's system prompt with the project memory, if there are notes.
pub fn memory_prompt(notes: &[StoredNote]) -> Option<String> {
    let picked = recent_notes(notes);
    if picked.is_empty() {
        return None;
    }
    let mut s = String::from(
        "PROJECT MEMORY (notes the team saved in earlier work on this project; keep to them unless the owner says otherwise):",
    );
    for n in picked {
        s.push('\n');
        s.push_str(&note_line(n));
    }
    Some(s)
}
