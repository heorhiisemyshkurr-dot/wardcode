//! What a file write changed, line by line, for the chat (like a code review diff).

/// One line of a shown change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffLine {
    /// Unchanged line around a change: (new line number, text).
    Same(usize, String),
    /// Added line: (new line number, text).
    Added(usize, String),
    /// Removed line: (old line number, text).
    Removed(usize, String),
    /// Unchanged lines left out between two changes.
    Gap,
}

/// A file write as the chat shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    /// `true` when the file did not exist before.
    pub created: bool,
    pub added: usize,
    pub removed: usize,
    /// The changed lines with a little context; at most [`SHOWN_LINES`].
    pub lines: Vec<DiffLine>,
    /// Lines of the change not in `lines`.
    pub hidden: usize,
}

/// The change as plain text, for an agent's prompt (D-086).
pub fn as_text(c: &FileChange) -> String {
    let mut s = format!("=== {} {}+{} -{} ===\n", c.path, if c.created { "new file, " } else { "" }, c.added, c.removed);
    for l in &c.lines {
        match l {
            DiffLine::Same(n, t) => s.push_str(&format!("  {n:>4} {t}\n")),
            DiffLine::Added(n, t) => s.push_str(&format!("+ {n:>4} {t}\n")),
            DiffLine::Removed(n, t) => s.push_str(&format!("- {n:>4} {t}\n")),
            DiffLine::Gap => s.push_str("  ...\n"),
        }
    }
    if c.hidden > 0 {
        s.push_str(&format!("  ({} more changed lines: read the file itself)\n", c.hidden));
    }
    s
}

/// Unchanged lines shown around each change.
const CONTEXT: usize = 2;
/// Lines of a change shown in the chat.
pub const SHOWN_LINES: usize = 40;
/// Bigger files are counted, not compared line by line (the comparison is quadratic).
const MAX_COMPARED: usize = 2_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Same(usize, usize),
    Add(usize),
    Del(usize),
}

/// Longest common subsequence of lines: the classic table, fine for files agents write.
fn ops(old: &[&str], new: &[&str]) -> Vec<Op> {
    let (n, m) = (old.len(), new.len());
    let mut t = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[i][j] = if old[i] == new[j] { t[i + 1][j + 1] + 1 } else { t[i + 1][j].max(t[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n || j < m {
        if i < n && j < m && old[i] == new[j] {
            out.push(Op::Same(i, j));
            i += 1;
            j += 1;
        } else if j < m && (i == n || t[i][j + 1] >= t[i + 1][j]) {
            out.push(Op::Add(j));
            j += 1;
        } else {
            out.push(Op::Del(i));
            i += 1;
        }
    }
    out
}

/// The change from `old` (`None` = a new file) to `new`.
pub fn file_change(path: &str, old: Option<&str>, new: &str) -> FileChange {
    let old_lines: Vec<&str> = old.map(|o| o.lines().collect()).unwrap_or_default();
    let new_lines: Vec<&str> = new.lines().collect();
    let created = old.is_none();
    if old_lines.len() > MAX_COMPARED || new_lines.len() > MAX_COMPARED {
        return FileChange { path: path.into(), created, added: new_lines.len(), removed: old_lines.len(), lines: vec![], hidden: 0 };
    }
    let ops = ops(&old_lines, &new_lines);
    let added = ops.iter().filter(|o| matches!(o, Op::Add(_))).count();
    let removed = ops.iter().filter(|o| matches!(o, Op::Del(_))).count();
    // Keep changes and up to CONTEXT unchanged lines on each side of them.
    let changed: Vec<bool> = ops.iter().map(|o| !matches!(o, Op::Same(..))).collect();
    let near = |k: usize| {
        let lo = k.saturating_sub(CONTEXT);
        let hi = (k + CONTEXT).min(ops.len().saturating_sub(1));
        (lo..=hi).any(|x| changed[x])
    };
    let mut all = Vec::new();
    let mut skipped = false;
    for (k, op) in ops.iter().enumerate() {
        if !near(k) {
            skipped = true;
            continue;
        }
        if skipped && !all.is_empty() {
            all.push(DiffLine::Gap);
        }
        skipped = false;
        all.push(match *op {
            Op::Same(_, j) => DiffLine::Same(j + 1, new_lines[j].to_string()),
            Op::Add(j) => DiffLine::Added(j + 1, new_lines[j].to_string()),
            Op::Del(i) => DiffLine::Removed(i + 1, old_lines[i].to_string()),
        });
    }
    let hidden = all.len().saturating_sub(SHOWN_LINES);
    all.truncate(SHOWN_LINES);
    FileChange { path: path.into(), created, added, removed, lines: all, hidden }
}
