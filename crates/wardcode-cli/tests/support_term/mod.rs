//! A terminal just real enough to catch drawing mistakes.
//!
//! It understands the handful of sequences `Screen` emits — move the cursor, clear
//! the line, clear from the cursor down, write text that wraps and scrolls — and
//! keeps what the window would show. That is the only way to see a leftover frame
//! in a test instead of in a screenshot.
//!
//! It can behave like either kind of terminal on a resize: one that lays the old
//! rows out again at the new width (Windows Terminal does) and one that leaves them
//! where they were. The drawing has to survive both, because a program cannot tell
//! which kind it is talking to.

use std::io::Write;
use std::sync::{Arc, Mutex};

#[derive(Debug, Default)]
pub struct Term {
    pub cols: usize,
    pub rows: usize,
    /// What the window shows, top row first.
    pub screen: Vec<String>,
    /// For each row: is it the tail of the row above, wrapped by the terminal rather
    /// than started by a newline? Only these may be joined again on a resize.
    wrapped: Vec<bool>,
    /// Rows that scrolled off the top: the history the owner scrolls back to.
    pub history: Vec<String>,
    pub row: usize,
    pub col: usize,
    /// Bytes not yet parsed. An escape sequence can arrive in pieces: crossterm
    /// writes `ESC[` and `1G` as separate writes, so a half sequence must be kept
    /// rather than thrown away, or its tail prints as text.
    pending: String,
}

impl Term {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self { cols, rows, screen: vec![String::new(); rows], wrapped: vec![false; rows], ..Default::default() }
    }

    /// Resize the way a terminal that does not lay old rows out again does: the rows
    /// on screen keep exactly the text they had.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols;
        self.rows = rows;
        self.screen.resize(rows, String::new());
        self.wrapped.resize(rows, false);
        self.row = self.row.min(rows.saturating_sub(1));
    }

    /// Resize the way a terminal that reflows does: wrapped rows are joined back
    /// together and broken again at the new width.
    pub fn resize_reflow(&mut self, cols: usize, rows: usize) {
        // Blank rows at the bottom are space the window has left, not lines: laying
        // them out again would push the real content off the top.
        let used = self.screen.iter().rposition(|l| !l.is_empty()).map_or(0, |i| i + 1);
        let mut logical: Vec<String> = Vec::new();
        for (i, line) in self.screen.iter().take(used).enumerate() {
            if self.wrapped.get(i).copied().unwrap_or(false)
                && let Some(last) = logical.last_mut()
            {
                last.push_str(line);
            } else {
                logical.push(line.clone());
            }
        }

        let mut screen: Vec<String> = Vec::new();
        let mut wrapped: Vec<bool> = Vec::new();
        for line in logical {
            let chars: Vec<char> = line.chars().collect();
            if chars.is_empty() {
                screen.push(String::new());
                wrapped.push(false);
                continue;
            }
            for (k, chunk) in chars.chunks(cols.max(1)).enumerate() {
                screen.push(chunk.iter().collect());
                wrapped.push(k > 0);
            }
        }

        while screen.len() > rows {
            self.history.push(screen.remove(0));
            wrapped.remove(0);
        }
        screen.resize(rows, String::new());
        wrapped.resize(rows, false);

        let last = screen.iter().rposition(|l| !l.is_empty()).unwrap_or(0);
        self.cols = cols;
        self.rows = rows;
        self.col = screen[last].chars().count().min(cols.saturating_sub(1));
        self.row = last;
        self.screen = screen;
        self.wrapped = wrapped;
    }

    /// Everything ever shown, history first: what the owner can scroll through.
    pub fn everything(&self) -> Vec<String> {
        let mut all = self.history.clone();
        all.extend(self.screen.iter().cloned());
        all
    }

    /// How many rows anywhere contain `needle`.
    pub fn count(&self, needle: &str) -> usize {
        self.everything().iter().filter(|line| line.contains(needle)).count()
    }

    fn scroll(&mut self) {
        self.history.push(self.screen.remove(0));
        self.wrapped.remove(0);
        self.screen.push(String::new());
        self.wrapped.push(false);
        self.row = self.rows.saturating_sub(1);
    }

    fn put(&mut self, ch: char) {
        if self.col >= self.cols {
            self.wrap();
        }
        while self.row >= self.rows {
            self.scroll();
        }
        let line = &mut self.screen[self.row];
        let mut chars: Vec<char> = line.chars().collect();
        while chars.len() <= self.col {
            chars.push(' ');
        }
        chars[self.col] = ch;
        *line = chars.into_iter().collect();
        self.col += 1;
    }

    /// The terminal ran out of width and continued on the next row.
    fn wrap(&mut self) {
        self.step_down();
        if self.row < self.rows {
            self.wrapped[self.row] = true;
        }
    }

    /// A newline: the next row starts a line of its own.
    fn newline(&mut self) {
        self.step_down();
        if self.row < self.rows {
            self.wrapped[self.row] = false;
        }
    }

    fn step_down(&mut self) {
        self.col = 0;
        self.row += 1;
        while self.row >= self.rows {
            self.scroll();
        }
    }

    fn clear_from_cursor_down(&mut self) {
        if self.row < self.rows {
            let kept: String = self.screen[self.row].chars().take(self.col).collect();
            self.screen[self.row] = kept;
        }
        for r in (self.row + 1)..self.rows {
            self.screen[r].clear();
            self.wrapped[r] = false;
        }
    }

    fn csi(&mut self, params: &str, final_byte: char) {
        let raw = params.trim_start_matches('?').parse::<usize>().unwrap_or(0);
        let n = raw.max(1);
        match final_byte {
            'A' => self.row = self.row.saturating_sub(n),
            'B' => self.row = (self.row + n).min(self.rows.saturating_sub(1)),
            'G' => self.col = raw.saturating_sub(1),
            'H' => {
                self.row = 0;
                self.col = 0;
            }
            'J' if raw == 0 => self.clear_from_cursor_down(),
            'J' if raw == 2 => {
                for line in &mut self.screen {
                    line.clear();
                }
            }
            'J' if raw == 3 => self.history.clear(),
            'K' if raw == 2 && self.row < self.rows => self.screen[self.row].clear(),
            // Colours, synchronized update and anything else change nothing here.
            _ => {}
        }
    }
}

impl Write for Term {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.pending.push_str(&String::from_utf8_lossy(buf));
        let text = std::mem::take(&mut self.pending);
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '\x1b' => {
                    // ESC [ params final. If the whole sequence is not here yet,
                    // keep it for the next write instead of printing its pieces.
                    let Some(&'[') = chars.get(i + 1) else {
                        if chars.len() - i < 2 {
                            self.pending = chars[i..].iter().collect();
                            return Ok(buf.len());
                        }
                        i += 1;
                        continue;
                    };
                    let mut k = i + 2;
                    while k < chars.len() && !('@'..='~').contains(&chars[k]) {
                        k += 1;
                    }
                    if k == chars.len() {
                        self.pending = chars[i..].iter().collect();
                        return Ok(buf.len());
                    }
                    let params: String = chars[i + 2..k].iter().collect();
                    self.csi(&params, chars[k]);
                    i = k + 1;
                }
                '\r' => {
                    self.col = 0;
                    i += 1;
                }
                '\n' => {
                    self.newline();
                    i += 1;
                }
                c => {
                    self.put(c);
                    i += 1;
                }
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A terminal that `Screen` can be handed, while the test still sees it.
#[derive(Clone, Default)]
pub struct SharedTerm(pub Arc<Mutex<Term>>);

impl SharedTerm {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self(Arc::new(Mutex::new(Term::new(cols, rows))))
    }

    pub fn writer(&self) -> Box<dyn Write + Send> {
        Box::new(self.clone())
    }

    pub fn count(&self, needle: &str) -> usize {
        self.0.lock().unwrap().count(needle)
    }

    pub fn resize(&self, cols: usize, rows: usize) {
        self.0.lock().unwrap().resize(cols, rows);
    }

    pub fn resize_reflow(&self, cols: usize, rows: usize) {
        self.0.lock().unwrap().resize_reflow(cols, rows);
    }

    pub fn everything(&self) -> Vec<String> {
        self.0.lock().unwrap().everything()
    }

    /// The window and the history, as one block of text, for a failure message.
    pub fn dump(&self) -> String {
        self.everything().join("\n")
    }
}

impl Write for SharedTerm {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
