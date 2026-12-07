use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use wardcode_cli::input::{Action, Editor};

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn type_text(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        assert_eq!(ed.handle(press(KeyCode::Char(c))), Action::None);
    }
}

#[test]
fn typing_and_enter_sends() {
    let mut ed = Editor::default();
    type_text(&mut ed, " add README ");
    assert_eq!(ed.buffer, " add README ");
    assert_eq!(ed.handle(press(KeyCode::Enter)), Action::Send("add README".into()));
    assert_eq!(ed.buffer, "");
}

#[test]
fn backspace_removes_last_char() {
    let mut ed = Editor::default();
    type_text(&mut ed, "hiя");
    ed.handle(press(KeyCode::Backspace));
    assert_eq!(ed.buffer, "hi");
    ed.handle(press(KeyCode::Backspace));
    ed.handle(press(KeyCode::Backspace));
    ed.handle(press(KeyCode::Backspace));
    assert_eq!(ed.buffer, "");
}

#[test]
fn release_events_are_ignored() {
    let mut ed = Editor::default();
    let release = KeyEvent::new_with_kind_and_state(
        KeyCode::Char('a'),
        KeyModifiers::NONE,
        KeyEventKind::Release,
        KeyEventState::NONE,
    );
    assert_eq!(ed.handle(release), Action::None);
    assert_eq!(ed.buffer, "");
}

#[test]
fn slash_stop_is_sent_as_a_command() {
    let mut ed = Editor::default();
    type_text(&mut ed, "/stop");
    assert_eq!(ed.handle(press(KeyCode::Enter)), Action::Send("/stop".into()));
}

#[test]
fn ctrl_c_stops() {
    let mut ed = Editor::default();
    type_text(&mut ed, "half");
    assert_eq!(ed.handle(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)), Action::Stop);
}

#[test]
fn empty_enter_does_nothing() {
    let mut ed = Editor::default();
    type_text(&mut ed, "   ");
    assert_eq!(ed.handle(press(KeyCode::Enter)), Action::None);
    assert_eq!(ed.buffer, "");
}

#[test]
fn a_paste_keeps_its_lines_and_is_sent_by_one_enter() {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use wardcode_cli::input::{Action, Editor};
    let mut e = Editor::default();
    e.paste("1. Dark theme\r\n2. Install block\r3. Agents");
    assert_eq!(e.buffer, "1. Dark theme\n2. Install block\n3. Agents");
    let enter = KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Press);
    assert_eq!(e.handle(enter), Action::Send("1. Dark theme\n2. Install block\n3. Agents".into()));
}

fn keys(text: &str) -> Vec<KeyEvent> {
    text.chars().map(|c| press(if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) })).collect()
}

#[test]
fn keys_that_arrive_at_once_are_one_paste() {
    use wardcode_cli::input::{Input, burst_inputs};
    // Windows: a pasted list arrives as key presses, Enter between the lines.
    assert_eq!(burst_inputs(&keys("1. Dark\n2. Install")), vec![Input::Paste("1. Dark\n2. Install".into())]);
    // A copied block that ends with a line break waits for the owner's own Enter.
    assert_eq!(burst_inputs(&keys("1. Dark\n2. Install\n")), vec![Input::Paste("1. Dark\n2. Install\n".into())]);
    // Typing: one key at a time.
    assert_eq!(burst_inputs(&keys("a")), vec![Input::Key(press(KeyCode::Char('a')))]);
    assert_eq!(burst_inputs(&keys("\n")), vec![Input::Key(press(KeyCode::Enter))]);
    // Two keys rolled fast, the last an Enter: the word is typed and the Enter sends.
    assert_eq!(burst_inputs(&keys("k\n")), vec![Input::Paste("k".into()), Input::Key(press(KeyCode::Enter))]);
}

#[test]
fn a_big_paste_shows_as_its_line_count_and_is_sent_whole() {
    wardcode_cli::i18n::set_lang(wardcode_cli::i18n::Lang::En);
    let mut e = Editor::default();
    type_text(&mut e, "fix this: ");
    let big = (1..=42).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
    e.paste(&big);
    assert_eq!(e.buffer, "fix this: [Pasted text #1: 42 lines]");
    type_text(&mut e, " thanks");
    e.paste(&"x".repeat(500));
    assert!(e.buffer.ends_with(" thanks[Pasted text #2: 1 line]"), "{}", e.buffer);
    let Action::Send(sent) = e.handle(press(KeyCode::Enter)) else { panic!() };
    assert_eq!(sent, format!("fix this: {big} thanks{}", "x".repeat(500)));
    assert_eq!(e.buffer, "");
    // A small paste stays as it is.
    e.paste("short\ntext");
    assert_eq!(e.buffer, "short\ntext");
}

#[test]
fn backspace_removes_a_folded_paste_whole() {
    wardcode_cli::i18n::set_lang(wardcode_cli::i18n::Lang::En);
    let mut e = Editor::default();
    type_text(&mut e, "hi ");
    e.paste(&"a\n".repeat(10));
    e.handle(press(KeyCode::Backspace));
    assert_eq!(e.buffer, "hi ");
    assert_eq!(e.handle(press(KeyCode::Enter)), Action::Send("hi".into()));
    e.paste(&"a\n".repeat(10));
    e.clear();
    type_text(&mut e, "ok");
    assert_eq!(e.handle(press(KeyCode::Enter)), Action::Send("ok".into()));
}

#[test]
fn the_input_box_shows_line_breaks_as_a_mark() {
    use wardcode_cli::view::{Focus, InputView, input_panel};
    let v = InputView { buffer: "one\ntwo", hint: "", title: "message", help: "", cursor: None, at: None, focus: Focus::Typing };
    let out = input_panel(&v, 60, false);
    assert!(out.contains("one⏎two"), "{out}");
}

#[test]
fn arrows_move_the_cursor_and_typing_goes_there() {
    let mut e = Editor::default();
    type_text(&mut e, "helo");
    e.handle(press(KeyCode::Left));
    type_text(&mut e, "l");
    assert_eq!(e.buffer, "hello");
    assert_eq!(e.cursor_chars(), 4);
    e.handle(press(KeyCode::Home));
    type_text(&mut e, "я ");
    assert_eq!(e.buffer, "я hello");
    e.handle(press(KeyCode::Delete));
    assert_eq!(e.buffer, "я ello", "Delete removes the letter after the cursor");
    e.handle(press(KeyCode::End));
    e.handle(press(KeyCode::Backspace));
    assert_eq!(e.buffer, "я ell");
    // At either end the arrows stop.
    for _ in 0..20 {
        e.handle(press(KeyCode::Left));
    }
    assert_eq!(e.cursor_chars(), 0);
    e.handle(press(KeyCode::Backspace));
    assert_eq!(e.buffer, "я ell");
    for _ in 0..20 {
        e.handle(press(KeyCode::Right));
    }
    assert_eq!(e.cursor_chars(), 5);
}

#[test]
fn a_folded_paste_is_one_step_for_the_arrows_and_delete() {
    wardcode_cli::i18n::set_lang(wardcode_cli::i18n::Lang::En);
    let mut e = Editor::default();
    type_text(&mut e, "ab");
    e.handle(press(KeyCode::Left));
    e.paste(&"x\n".repeat(10));
    assert_eq!(e.buffer, "a[Pasted text #1: 10 lines]b");
    e.handle(press(KeyCode::Left));
    assert_eq!(e.cursor_chars(), 1, "jumps over the label");
    e.handle(press(KeyCode::Delete));
    assert_eq!(e.buffer, "ab");
    assert_eq!(e.handle(press(KeyCode::Enter)), Action::Send("ab".into()));
}

#[test]
fn up_and_down_bring_back_earlier_messages() {
    let mut e = Editor::default();
    for m in ["first", "second", "second"] {
        type_text(&mut e, m);
        e.handle(press(KeyCode::Enter));
    }
    type_text(&mut e, "draft");
    e.handle(press(KeyCode::Up));
    assert_eq!(e.buffer, "second", "the newest first, a repeat kept once");
    e.handle(press(KeyCode::Up));
    assert_eq!(e.buffer, "first");
    e.handle(press(KeyCode::Up));
    assert_eq!(e.buffer, "first", "stops at the oldest");
    e.handle(press(KeyCode::Down));
    assert_eq!(e.buffer, "second");
    e.handle(press(KeyCode::Down));
    assert_eq!(e.buffer, "draft", "past the newest: what was being typed");
    e.handle(press(KeyCode::Up));
    type_text(&mut e, "!");
    assert_eq!(e.handle(press(KeyCode::Enter)), Action::Send("second!".into()), "an earlier message can be changed and sent");
}

#[test]
fn a_forgotten_message_never_comes_back() {
    let mut e = Editor::default();
    type_text(&mut e, "hello");
    e.handle(press(KeyCode::Enter));
    type_text(&mut e, "sk-or-secret");
    let Action::Send(key) = e.handle(press(KeyCode::Enter)) else { panic!() };
    e.forget(&key);
    e.handle(press(KeyCode::Up));
    assert_eq!(e.buffer, "hello");
    e.handle(press(KeyCode::Up));
    assert_eq!(e.buffer, "hello", "the key is not in the history");
}

#[test]
fn the_box_shows_the_cursor_where_it_stands() {
    use wardcode_cli::view::{Focus, InputView, input_panel};
    let v = InputView { buffer: "hello", hint: "", title: "message", help: "", cursor: Some(true), at: Some(2), focus: Focus::Typing };
    let out = input_panel(&v, 60, false);
    assert!(out.contains("he▏llo"), "{out}");
    // A long text scrolls so the cursor stays in sight.
    let long = format!("START{}END", "x".repeat(200));
    let v = InputView { buffer: &long, hint: "", title: "message", help: "", cursor: Some(true), at: Some(2), focus: Focus::Typing };
    let out = input_panel(&v, 60, false);
    assert!(out.contains("ST▏ART") && !out.contains("END"), "{out}");
    let v = InputView { at: None, ..v };
    let out = input_panel(&v, 60, false);
    assert!(out.contains("END▏") && !out.contains("START"), "{out}");
}
