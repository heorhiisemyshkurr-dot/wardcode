//! One-line message editor for the input box.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// What a key press asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    /// Send this message to the team chat.
    Send(String),
    /// Ctrl+C: stop the team, or quit when nothing runs.
    Stop,
}

#[derive(Debug, Default)]
pub struct Editor {
    pub buffer: String,
    /// Where the next character goes: a byte offset in `buffer`, on a character boundary.
    cursor: usize,
    /// Big pastes shown in the box by a short label: (label, text).
    pastes: Vec<(String, String)>,
    /// Messages sent before, oldest first (↑ and ↓ bring them back).
    history: Vec<String>,
    /// Which of them is in the box while going through the history, and what was typed
    /// before the first ↑.
    browsing: Option<usize>,
    draft: String,
}

/// A paste longer than this many lines or characters shows as a label, not the text.
pub const FOLD_LINES: usize = 3;
pub const FOLD_CHARS: usize = 200;
/// Messages kept for ↑.
pub const HISTORY_LIMIT: usize = 100;

impl Editor {
    pub fn handle(&mut self, k: KeyEvent) -> Action {
        // Windows reports both press and release; act on presses only.
        if k.kind != KeyEventKind::Press {
            return Action::None;
        }
        self.cursor = self.cursor.min(self.buffer.len());
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char('c') if ctrl => return Action::Stop,
            KeyCode::Char(c) if !ctrl => {
                self.buffer.insert(self.cursor, c);
                self.cursor += c.len_utf8();
            }
            KeyCode::Backspace => match self.label_ending_at(self.cursor) {
                // A folded paste goes as a whole, like one character.
                Some((start, i)) => {
                    self.buffer.replace_range(start..self.cursor, "");
                    self.pastes.remove(i);
                    self.cursor = start;
                }
                None => {
                    if let Some(prev) = self.prev_boundary() {
                        self.buffer.replace_range(prev..self.cursor, "");
                        self.cursor = prev;
                    }
                }
            },
            KeyCode::Delete => match self.label_starting_at(self.cursor) {
                Some((end, i)) => {
                    self.buffer.replace_range(self.cursor..end, "");
                    self.pastes.remove(i);
                }
                None => {
                    if let Some(next) = self.next_boundary() {
                        self.buffer.replace_range(self.cursor..next, "");
                    }
                }
            },
            KeyCode::Left => {
                self.cursor = match self.label_ending_at(self.cursor) {
                    Some((start, _)) => start,
                    None => self.prev_boundary().unwrap_or(0),
                }
            }
            KeyCode::Right => {
                self.cursor = match self.label_starting_at(self.cursor) {
                    Some((end, _)) => end,
                    None => self.next_boundary().unwrap_or(self.buffer.len()),
                }
            }
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.buffer.len(),
            KeyCode::Up => self.history_step(true),
            KeyCode::Down => self.history_step(false),
            KeyCode::Enter => {
                let text = self.take().trim().to_string();
                if text.is_empty() {
                    return Action::None;
                }
                if self.history.last() != Some(&text) {
                    self.history.push(text.clone());
                    if self.history.len() > HISTORY_LIMIT {
                        self.history.remove(0);
                    }
                }
                return Action::Send(text);
            }
            _ => {}
        }
        Action::None
    }

    /// Drop `text` from the history: an API key typed into the box must never come back
    /// on ↑, in plain view.
    pub fn forget(&mut self, text: &str) {
        self.history.retain(|h| h != text);
    }

    /// Attach a picture file at the cursor: the box shows "[Image #1]", the message sent
    /// carries "[image: <path>]", which the team turns into the picture (D-064).
    pub fn attach_image(&mut self, path: &str) {
        self.cursor = self.cursor.min(self.buffer.len());
        let n = self.pastes.iter().filter(|(_, text)| text.starts_with("[image: ")).count() + 1;
        let label = crate::i18n::trf("[Image #{n}]", &[("n", &n.to_string())]);
        self.pastes.push((label.clone(), format!("[image: {path}]")));
        self.buffer.insert_str(self.cursor, &label);
        self.cursor += label.len();
    }

    /// The word the cursor stands at the end of (from the last space before it).
    pub fn current_word(&self) -> &str {
        let at = self.cursor.min(self.buffer.len());
        let before = &self.buffer[..at];
        let start = before.char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8());
        &self.buffer[start..at]
    }

    /// Replace [`Editor::current_word`] with `word` (a completed `@file`).
    pub fn replace_current_word(&mut self, word: &str) {
        let at = self.cursor.min(self.buffer.len());
        let start = at - self.current_word().len();
        self.buffer.replace_range(start..at, word);
        self.cursor = start + word.len();
    }

    /// The cursor as a character count from the start (for drawing it).
    pub fn cursor_chars(&self) -> usize {
        self.buffer[..self.cursor.min(self.buffer.len())].chars().count()
    }

    /// Replace what is in the box (a completed command); the cursor goes to the end.
    pub fn set(&mut self, text: &str) {
        self.clear();
        self.buffer.push_str(text);
        self.cursor = self.buffer.len();
    }

    fn prev_boundary(&self) -> Option<usize> {
        self.buffer[..self.cursor].char_indices().next_back().map(|(i, _)| i)
    }

    fn next_boundary(&self) -> Option<usize> {
        self.buffer[self.cursor..].chars().next().map(|c| self.cursor + c.len_utf8())
    }

    /// A folded paste's label that ends at `at`: (its start, its index).
    fn label_ending_at(&self, at: usize) -> Option<(usize, usize)> {
        self.pastes.iter().enumerate().find_map(|(i, (label, _))| {
            let start = at.checked_sub(label.len())?;
            (self.buffer.get(start..at) == Some(label.as_str())).then_some((start, i))
        })
    }

    /// A folded paste's label that starts at `at`: (its end, its index).
    fn label_starting_at(&self, at: usize) -> Option<(usize, usize)> {
        self.pastes.iter().enumerate().find_map(|(i, (label, _))| {
            let end = at + label.len();
            (self.buffer.get(at..end) == Some(label.as_str())).then_some((end, i))
        })
    }

    /// ↑ (`back`) or ↓ through the messages sent before; ↓ past the newest brings back
    /// what was being typed.
    fn history_step(&mut self, back: bool) {
        if self.history.is_empty() {
            return;
        }
        let next = match (self.browsing, back) {
            (None, true) => {
                self.draft = self.take();
                Some(self.history.len() - 1)
            }
            (None, false) => return,
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) if i + 1 < self.history.len() => Some(i + 1),
            (Some(_), false) => None,
        };
        let text = match next {
            Some(i) => self.history[i].clone(),
            None => std::mem::take(&mut self.draft),
        };
        self.clear();
        // A long message comes back folded again, as when it was pasted.
        self.paste(&text);
        self.browsing = next;
    }

    /// Pasted text goes in whole at the cursor, its line breaks kept: the message is
    /// sent only by an Enter the owner presses. A big one shows as "[Pasted text #1: 42
    /// lines]" (the box is one line, and a wall of text hid what was typed around it),
    /// and the whole text is sent.
    pub fn paste(&mut self, text: &str) {
        self.cursor = self.cursor.min(self.buffer.len());
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let lines = text.trim_end_matches('\n').lines().count();
        let shown = if lines <= FOLD_LINES && text.chars().count() <= FOLD_CHARS {
            text
        } else {
            let n = self.pastes.len() + 1;
            let label = crate::i18n::trf(
                "[Pasted text #{n}: {lines}]",
                &[("n", &n.to_string()), ("lines", &crate::view::plural(lines as u32, "line", "lines"))],
            );
            self.pastes.push((label.clone(), text));
            label
        };
        self.buffer.insert_str(self.cursor, &shown);
        self.cursor += shown.len();
    }

    /// The message as it will be sent: folded pastes put back in. Empties the box.
    pub fn take(&mut self) -> String {
        let mut text = std::mem::take(&mut self.buffer);
        for (label, pasted) in self.pastes.drain(..) {
            text = text.replacen(&label, &pasted, 1);
        }
        self.cursor = 0;
        self.browsing = None;
        text
    }

    /// Empty the box, folded pastes too.
    pub fn clear(&mut self) {
        self.buffer.clear();
        self.pastes.clear();
        self.cursor = 0;
        self.browsing = None;
    }
}

/// What the terminal gave: a key the owner pressed, or text pasted at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Key(KeyEvent),
    Paste(String),
}

/// Keys that type text: a paste on Windows arrives as a stream of these.
fn is_text_key(k: &KeyEvent) -> bool {
    k.kind == KeyEventKind::Press
        && match k.code {
            KeyCode::Char(_) => !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT),
            KeyCode::Enter => true,
            _ => false,
        }
}

/// What a burst of text keys pressed at once means. Nobody types two keys within
/// milliseconds, so more than one is a paste: Windows delivers a paste as separate key
/// presses, and each line used to go out as its own message (live). One key is typing.
/// A last Enter belongs to the paste when it is a real text (several lines, or long), so a
/// copied block that ends with a line break is not sent before the owner sees it.
pub fn burst_inputs(keys: &[KeyEvent]) -> Vec<Input> {
    if keys.len() <= 1 {
        return keys.iter().copied().map(Input::Key).collect();
    }
    let text: String = keys
        .iter()
        .map(|k| match k.code {
            KeyCode::Char(c) => c,
            _ => '\n',
        })
        .collect();
    let body = text.strip_suffix('\n').unwrap_or(&text);
    let real_paste = body.contains('\n') || body.chars().count() >= 16;
    if text.ends_with('\n') && !real_paste {
        let mut out = Vec::new();
        if !body.is_empty() {
            out.push(Input::Paste(body.to_string()));
        }
        out.push(Input::Key(keys[keys.len() - 1]));
        return out;
    }
    vec![Input::Paste(text)]
}

/// Read terminal events into `tx` until it closes: keys, and pastes (a terminal's
/// bracketed paste, or text keys that arrive at once).
pub fn read_inputs(tx: tokio::sync::mpsc::UnboundedSender<Input>) {
    use crossterm::event::{Event, poll, read};
    use std::collections::VecDeque;
    use std::time::Duration;
    let mut queue: VecDeque<Event> = VecDeque::new();
    let next = |queue: &mut VecDeque<Event>, wait: Option<Duration>| -> Option<Event> {
        if let Some(e) = queue.pop_front() {
            return Some(e);
        }
        if let Some(w) = wait
            && !poll(w).unwrap_or(false)
        {
            return None;
        }
        read().ok()
    };
    loop {
        let Some(ev) = next(&mut queue, None) else { return };
        let inputs = match ev {
            Event::Paste(s) => vec![Input::Paste(s)],
            Event::Key(k) if is_text_key(&k) => {
                // Gather what follows at once (releases come between presses on Windows).
                let mut burst = vec![k];
                while let Some(e) = next(&mut queue, Some(Duration::from_millis(8))) {
                    match e {
                        Event::Key(n) if is_text_key(&n) => burst.push(n),
                        Event::Key(n) if n.kind != KeyEventKind::Press => {}
                        other => {
                            queue.push_front(other);
                            break;
                        }
                    }
                }
                burst_inputs(&burst)
            }
            Event::Key(k) => vec![Input::Key(k)],
            _ => continue,
        };
        for input in inputs {
            if tx.send(input).is_err() {
                return;
            }
        }
    }
}
