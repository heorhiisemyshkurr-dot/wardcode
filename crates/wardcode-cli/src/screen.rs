//! The live terminal: lines scroll above, a redrawable block (input box, hints,
//! picker, status) stays at the bottom, and the banner can be redrawn in place
//! until the first line scrolls it away.
//!
//! Where the block is on screen is worked out from the widths of the lines last
//! written and the width of the window. Those two have to agree: see
//! [`Screen::drawn_cols`].

use std::io::Write;

use crossterm::{QueueableCommand, cursor, execute, terminal};

pub struct Screen {
    /// Where the drawing goes. A test puts a buffer here instead of the terminal.
    out: Box<dyn Write + Send>,
    /// Fixed window size, for a test. `None` asks the terminal.
    size: Option<(u16, u16)>,
    bottom: Vec<String>,
    /// Visible width of each line of the block now on screen: after the window gets
    /// narrower the terminal wraps them onto more rows, and the redraw must go up
    /// over all of them.
    drawn_widths: Vec<usize>,
    /// The width of the window when those lines were written.
    ///
    /// The block on screen was laid out at that width, so that is the width the
    /// redraw must count rows with. Using today's width after the window was
    /// resized gives the wrong number of rows, and when it comes out too small the
    /// clear starts partway down the old block and leaves its top on screen for
    /// good.
    drawn_cols: usize,
    /// Visible widths of the banner lines, while the banner is on screen.
    banner: Option<Vec<usize>>,
    /// Visible widths of the lines printed after the banner: the banner is redrawn above
    /// them as long as it has not scrolled out of the window.
    after_banner: Vec<usize>,
    active: bool,
}

impl Screen {
    /// Switch the terminal to raw mode and hide the cursor.
    pub fn start() -> std::io::Result<Screen> {
        terminal::enable_raw_mode()?;
        execute!(std::io::stdout(), cursor::Hide)?;
        // A pasted text arrives whole where the terminal supports it.
        let _ = execute!(std::io::stdout(), crossterm::event::EnableBracketedPaste);
        Ok(Screen::on(Box::new(std::io::stdout()), None))
    }

    /// A screen that draws into `out` and believes the window is `cols` by `rows`.
    /// For tests: nothing is done to the real terminal.
    pub fn for_test(out: Box<dyn Write + Send>, cols: u16, rows: u16) -> Screen {
        Screen::on(out, Some((cols, rows)))
    }

    fn on(out: Box<dyn Write + Send>, size: Option<(u16, u16)>) -> Screen {
        Screen {
            out,
            size,
            bottom: vec![],
            drawn_widths: vec![],
            drawn_cols: 0,
            banner: None,
            after_banner: vec![],
            active: true,
        }
    }

    /// Pretend the window changed size. For tests; the real one is asked each time.
    pub fn resize_for_test(&mut self, cols: u16, rows: u16) {
        self.size = Some((cols, rows));
    }

    fn size(&self) -> (usize, usize) {
        match self.size {
            Some((w, h)) => (w as usize, h as usize),
            None => terminal::size().map(|(w, h)| (w as usize, h as usize)).unwrap_or((80, 0)),
        }
    }

    /// How many rows to go up to reach the top of the block on screen.
    ///
    /// The block was laid out at the width of the window when it was written, which
    /// after a resize is not today's width. Which of the two is right depends on the
    /// terminal: some lay the old rows out again at the new width, some leave them
    /// as they were, and the program cannot tell which happened.
    ///
    /// So take the larger. Going up too far clears a line or two of history above;
    /// going up too little leaves the top of the old block on screen for good, which
    /// is the frame that gets stranded when the window is widened. Of the two, the
    /// recoverable one is the right mistake to make.
    fn rows_to_block_top(&self) -> usize {
        let now = rows_above_last(&self.drawn_widths, self.size().0);
        match self.drawn_cols {
            0 => now,
            drawn => now.max(rows_above_last(&self.drawn_widths, drawn)),
        }
    }

    /// The width the block on screen was written at, or today's if nothing is drawn.
    fn rows_cols_drawn(&self) -> usize {
        if self.drawn_cols > 0 { self.drawn_cols } else { self.size().0 }
    }

    /// Print the banner; it can be redrawn with [`Screen::redraw_banner`] until something else is printed.
    pub fn banner(&mut self, text: &str) {
        self.banner = None;
        self.print(text);
        self.banner = Some(text.lines().map(visible_cols).collect());
        self.after_banner.clear();
    }

    /// Print `text` above the bottom block.
    pub fn print(&mut self, text: &str) {
        if self.banner.is_some() {
            self.after_banner.extend(text.lines().map(visible_cols));
        }
        if !self.active {
            let _ = writeln!(self.out, "{text}");
            return;
        }
        let (cols, _) = self.size();
        let up = self.rows_to_block_top();
        let Self { out, drawn_widths, drawn_cols, bottom, .. } = self;
        let out = &mut **out;
        let _ = out.queue(terminal::BeginSynchronizedUpdate);
        go_to_bottom_top(out, up);
        let _ = out.queue(terminal::Clear(terminal::ClearType::FromCursorDown));
        for line in text.lines() {
            let _ = write!(out, "{line}\r\n");
        }
        *drawn_widths = write_bottom(out, bottom);
        *drawn_cols = cols;
        let _ = out.queue(terminal::EndSynchronizedUpdate);
        let _ = out.flush();
    }

    /// Replace the bottom block.
    pub fn set_bottom(&mut self, lines: Vec<String>) {
        self.bottom = lines;
        if !self.active {
            return;
        }
        let (cols, _) = self.size();
        let up = self.rows_to_block_top();
        let Self { out, drawn_widths, drawn_cols, bottom, .. } = self;
        let out = &mut **out;
        let _ = out.queue(terminal::BeginSynchronizedUpdate);
        go_to_bottom_top(out, up);
        let _ = out.queue(terminal::Clear(terminal::ClearType::FromCursorDown));
        *drawn_widths = write_bottom(out, bottom);
        *drawn_cols = cols;
        let _ = out.queue(terminal::EndSynchronizedUpdate);
        let _ = out.flush();
    }

    /// Wipe the window and its scrollback (`/clear`); the next print starts at the top.
    pub fn clear(&mut self) {
        self.banner = None;
        self.after_banner.clear();
        self.drawn_widths.clear();
        self.drawn_cols = 0;
        if !self.active {
            return;
        }
        let out = &mut *self.out;
        let _ = out.queue(terminal::Clear(terminal::ClearType::All));
        let _ = out.queue(terminal::Clear(terminal::ClearType::Purge));
        let _ = out.queue(cursor::MoveTo(0, 0));
        let _ = out.flush();
    }

    /// The bottom block as last set.
    pub fn bottom_lines(&self) -> &[String] {
        &self.bottom
    }

    /// Replace the bottom block without drawing it; the next banner frame draws it.
    pub fn stage_bottom(&mut self, lines: Vec<String>) {
        self.bottom = lines;
    }

    /// Whether the banner is still where it was printed.
    pub fn banner_visible(&self) -> bool {
        let (cols, rows) = self.size();
        let Some(banner) = &self.banner else { return false };
        let used = block_rows(banner, cols) + block_rows(&self.after_banner, cols) + block_rows(&self.drawn_widths, cols);
        self.active && used < rows
    }

    /// Draw a new frame of the banner over the old one (same number of lines), above
    /// whatever was printed after it, while it is still in the window.
    pub fn redraw_banner(&mut self, text: &str) {
        if !self.banner_visible() {
            return;
        }
        let (cols, _) = self.size();
        let up = self.rows_to_block_top();
        let widths = self.banner.clone().unwrap_or_default();
        let after = block_rows(&self.after_banner, cols).max(block_rows(&self.after_banner, self.rows_cols_drawn()));
        let banner_up = block_rows(&widths, cols).max(block_rows(&widths, self.rows_cols_drawn()));
        let above = banner_up + after;
        let Self { out, drawn_widths, drawn_cols, bottom, .. } = self;
        let out = &mut **out;
        let _ = out.queue(terminal::BeginSynchronizedUpdate);
        go_to_bottom_top(out, up);
        if above > 0 {
            let _ = out.queue(cursor::MoveUp(above.min(u16::MAX as usize) as u16));
        }
        for line in text.lines().take(widths.len()) {
            let _ = out.queue(terminal::Clear(terminal::ClearType::CurrentLine));
            let _ = write!(out, "{line}\r\n");
        }
        if after > 0 {
            let _ = out.queue(cursor::MoveDown(after.min(u16::MAX as usize) as u16));
        }
        let _ = out.queue(cursor::MoveToColumn(0));
        let _ = out.queue(terminal::Clear(terminal::ClearType::FromCursorDown));
        *drawn_widths = write_bottom(out, bottom);
        *drawn_cols = cols;
        let _ = out.queue(terminal::EndSynchronizedUpdate);
        let _ = out.flush();
    }

    /// Remove the bottom block and give the terminal back. Safe to call twice.
    pub fn finish(&mut self) {
        if !self.active {
            return;
        }
        let up = self.rows_to_block_top();
        {
            let out = &mut *self.out;
            go_to_bottom_top(out, up);
            let _ = out.queue(terminal::Clear(terminal::ClearType::FromCursorDown));
            let _ = out.queue(cursor::Show);
            let _ = out.flush();
        }
        self.drawn_widths.clear();
        self.drawn_cols = 0;
        self.active = false;
        if self.size.is_none() {
            let _ = execute!(std::io::stdout(), crossterm::event::DisableBracketedPaste);
            let _ = terminal::disable_raw_mode();
        }
    }
}

fn go_to_bottom_top(out: &mut dyn Write, up: usize) {
    let _ = out.queue(cursor::MoveToColumn(0));
    // MoveUp(0) moves one line on some terminals, so skip it.
    if up > 0 {
        let _ = out.queue(cursor::MoveUp(up.min(u16::MAX as usize) as u16));
    }
}

fn write_bottom(out: &mut dyn Write, bottom: &[String]) -> Vec<usize> {
    let _ = write!(out, "{}", bottom.join("\r\n"));
    bottom.iter().map(|l| visible_cols(l)).collect()
}

/// Columns a line takes on screen: color codes take none.
pub fn visible_cols(line: &str) -> usize {
    let mut n = 0;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // CSI: ESC [ … final byte in @..~
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
        } else {
            n += 1;
        }
    }
    n
}

/// Screen rows taken by lines of these widths in a window `cols` wide.
pub fn block_rows(widths: &[usize], cols: usize) -> usize {
    let cols = cols.max(1);
    widths.iter().map(|w| w.div_ceil(cols).max(1)).sum()
}

/// How many screen rows lie above the cursor's row inside a block of lines with these
/// widths, in a window `cols` wide (each line takes at least one row, more when wrapped).
/// The cursor sits at the end of the last line.
pub fn rows_above_last(widths: &[usize], cols: usize) -> usize {
    let cols = cols.max(1);
    let rows = |w: usize| w.div_ceil(cols).max(1);
    match widths.split_last() {
        None => 0,
        Some((last, before)) => before.iter().map(|w| rows(*w)).sum::<usize>() + (last.saturating_sub(1)) / cols,
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.finish();
    }
}
