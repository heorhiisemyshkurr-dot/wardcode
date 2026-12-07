//! The bottom block must be replaced, never duplicated.
//!
//! These run `Screen` against a small terminal model, so a frame left behind shows
//! up as a failing test rather than as something the owner notices on screen.

#[path = "support_term/mod.rs"]
mod support_term;

use support_term::SharedTerm;
use wardcode_cli::screen::Screen;

/// A bottom block shaped like the real one: a framed input box, a help line and a
/// status line.
fn block(typed: &str) -> Vec<String> {
    vec![
        format!("╭─ message {}╮", "─".repeat(20)),
        format!("│ ❯ {typed}{} │", " ".repeat(20_usize.saturating_sub(typed.len()))),
        format!("╰{}╯", "─".repeat(31)),
        "  enter send · / commands · @ files".to_string(),
        "  ready · glm-5.3-flash · Standard".to_string(),
    ]
}

/// The same block plus the row the completion adds under it.
fn block_with_hint(typed: &str) -> Vec<String> {
    let mut lines = block(typed);
    lines.insert(4, "  › /model            choose the model".to_string());
    lines
}

#[test]
fn redrawing_replaces_the_block_instead_of_leaving_a_copy() {
    let term = SharedTerm::new(60, 20);
    let mut screen = Screen::for_test(term.writer(), 60, 20);

    screen.set_bottom(block(""));
    screen.set_bottom(block("/mo"));
    screen.set_bottom(block_with_hint("/mo"));

    assert_eq!(term.count("❯"), 1, "one input box, not several:\n{}", term.dump());
    assert_eq!(term.count("enter send"), 1, "one help line:\n{}", term.dump());
}

#[test]
fn printing_above_the_block_moves_the_block_down_without_copying_it() {
    let term = SharedTerm::new(60, 20);
    let mut screen = Screen::for_test(term.writer(), 60, 20);

    screen.set_bottom(block_with_hint("/mo"));
    screen.print("❯ /model");
    screen.print("✓ All agents now use glm-5.3-flash.");
    screen.set_bottom(block(""));

    assert_eq!(term.count("❯ /model"), 1, "the echoed command stays once:\n{}", term.dump());
    assert_eq!(term.count("enter send"), 1, "and the block was not duplicated:\n{}", term.dump());
    assert_eq!(term.count("choose the model"), 0, "the completion row is gone:\n{}", term.dump());
}

#[test]
fn a_window_made_wider_does_not_leave_the_old_block_behind() {
    // The reported bug. The block is drawn in a narrow window, where its lines wrap
    // onto two rows each. The window is then widened. If the redraw counts rows at
    // the new width it goes up too few rows, clears from the middle of the old
    // block, and its top stays on screen for good.
    let term = SharedTerm::new(30, 20);
    let mut screen = Screen::for_test(term.writer(), 30, 20);

    screen.set_bottom(block_with_hint("/mo"));

    term.resize(100, 20);
    screen.resize_for_test(100, 20);
    screen.set_bottom(block(""));

    assert_eq!(term.count("❯"), 1, "one input box after the window grew:\n{}", term.dump());
    assert_eq!(term.count("enter send"), 1, "one help line:\n{}", term.dump());
    assert_eq!(term.count("choose the model"), 0, "no leftover completion row:\n{}", term.dump());
}

#[test]
fn a_window_made_narrower_does_not_leave_the_old_block_behind() {
    let term = SharedTerm::new(100, 20);
    let mut screen = Screen::for_test(term.writer(), 100, 20);

    screen.set_bottom(block_with_hint("/mo"));

    term.resize(30, 20);
    screen.resize_for_test(30, 20);
    screen.set_bottom(block(""));

    assert_eq!(term.count("❯"), 1, "one input box after the window shrank:\n{}", term.dump());
    assert_eq!(term.count("choose the model"), 0, "no leftover completion row:\n{}", term.dump());
}

#[test]
fn resizing_twice_does_not_pile_up_frames() {
    let term = SharedTerm::new(40, 24);
    let mut screen = Screen::for_test(term.writer(), 40, 24);

    for (cols, typed) in [(40, ""), (90, "/mo"), (35, "/model"), (120, "")] {
        term.resize(cols, 24);
        screen.resize_for_test(cols as u16, 24);
        screen.set_bottom(block_with_hint(typed));
    }

    assert_eq!(term.count("❯"), 1, "still one box after four sizes:\n{}", term.dump());
    assert_eq!(term.count("enter send"), 1, "still one help line:\n{}", term.dump());
}

#[test]
fn the_block_survives_the_window_being_resized_between_prints() {
    let term = SharedTerm::new(50, 20);
    let mut screen = Screen::for_test(term.writer(), 50, 20);

    screen.set_bottom(block(""));
    screen.print("first line");

    term.resize(90, 20);
    screen.resize_for_test(90, 20);
    screen.print("second line");

    assert_eq!(term.count("first line"), 1, "{}", term.dump());
    assert_eq!(term.count("second line"), 1, "{}", term.dump());
    assert_eq!(term.count("enter send"), 1, "one block after a resize between prints:\n{}", term.dump());
}

#[test]
fn a_terminal_that_reflows_on_resize_is_handled_too() {
    // Windows Terminal lays the old rows out again at the new width. Then the block
    // takes fewer rows than it did, not more — the opposite mistake. The redraw has
    // to survive both, because a program cannot ask which kind of terminal it is.
    let term = SharedTerm::new(30, 20);
    let mut screen = Screen::for_test(term.writer(), 30, 20);

    screen.set_bottom(block_with_hint("/mo"));

    term.resize_reflow(100, 20);
    screen.resize_for_test(100, 20);
    screen.set_bottom(block(""));

    assert_eq!(term.count("❯"), 1, "one input box after a reflowing resize:\n{}", term.dump());
    assert_eq!(term.count("choose the model"), 0, "no leftover completion row:\n{}", term.dump());
}

#[test]
fn a_reflowing_terminal_made_narrower_keeps_one_block_too() {
    let term = SharedTerm::new(100, 20);
    let mut screen = Screen::for_test(term.writer(), 100, 20);

    screen.set_bottom(block_with_hint("/mo"));

    term.resize_reflow(30, 20);
    screen.resize_for_test(30, 20);
    screen.set_bottom(block(""));

    assert_eq!(term.count("❯"), 1, "one input box:\n{}", term.dump());
    assert_eq!(term.count("choose the model"), 0, "no leftover completion row:\n{}", term.dump());
}
