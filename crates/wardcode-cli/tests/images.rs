use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use wardcode_cli::images::image_path_in;
use wardcode_cli::input::{Action, Editor};

#[test]
fn a_dragged_picture_file_is_recognised() {
    let dir = tempfile::tempdir().unwrap();
    let shot = dir.path().join("my shot.PNG");
    std::fs::write(&shot, b"\x89PNG").unwrap();
    let p = shot.display().to_string();
    for pasted in [p.clone(), format!("\"{p}\""), format!("'{p}'"), format!("& '{p}'"), format!("  {p}\n")] {
        let got = image_path_in(&pasted).unwrap_or_else(|| panic!("{pasted}"));
        assert!(got.ends_with("my shot.PNG") && !got.starts_with(r"\\?\"), "{got}");
    }
    let txt = dir.path().join("notes.txt");
    std::fs::write(&txt, b"x").unwrap();
    assert_eq!(image_path_in(&txt.display().to_string()), None, "not a picture");
    assert_eq!(image_path_in(&dir.path().join("gone.png").display().to_string()), None, "no such file");
    assert_eq!(image_path_in("make it like shot.png please"), None, "text that names a picture");
}

#[test]
fn an_attached_picture_shows_as_a_label_and_is_sent_as_its_path() {
    wardcode_cli::i18n::set_lang(wardcode_cli::i18n::Lang::En);
    let press = |c| KeyEvent::new(c, KeyModifiers::NONE);
    let mut e = Editor::default();
    for c in "like ".chars() {
        e.handle(press(KeyCode::Char(c)));
    }
    e.attach_image(r"C:\pics\a.png");
    e.attach_image(r"C:\pics\b.png");
    assert_eq!(e.buffer, "like [Image #1][Image #2]");
    e.handle(press(KeyCode::Backspace));
    assert_eq!(e.buffer, "like [Image #1]", "Backspace removes a picture whole");
    assert_eq!(e.handle(press(KeyCode::Enter)), Action::Send(r"like [image: C:\pics\a.png]".into()));
}

/// Puts a picture in the real clipboard and reads it back (Windows; changes the clipboard).
#[test]
#[ignore]
#[cfg(windows)]
fn live_clipboard_picture_is_saved() {
    // A screenshot-sized picture.
    let set = "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; \
               $b = New-Object System.Drawing.Bitmap 1920,1080; [System.Windows.Forms.Clipboard]::SetImage($b)";
    assert!(std::process::Command::new("powershell").args(["-NoProfile", "-STA", "-Command", set]).status().unwrap().success());
    let dir = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let path = wardcode_cli::images::save_clipboard_image(dir.path()).unwrap();
    let took = started.elapsed();
    eprintln!("clipboard picture saved in {took:?}");
    assert!(took < std::time::Duration::from_millis(1_000), "pasting a screenshot must feel instant: {took:?}");
    let decoded = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap())).read_info().unwrap();
    assert_eq!((decoded.info().width, decoded.info().height), (1920, 1080), "{path}");
    let clear = "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Clipboard]::SetText('x')";
    std::process::Command::new("powershell").args(["-NoProfile", "-STA", "-Command", clear]).status().unwrap();
    assert!(wardcode_cli::images::save_clipboard_image(dir.path()).unwrap_err().contains("no picture"));
}

#[test]
fn ctrl_v_and_alt_v_paste_a_picture_in_any_layout() {
    use wardcode_cli::images::is_picture_key;
    let key = |c, m| KeyEvent::new(KeyCode::Char(c), m);
    for (c, m) in [('v', KeyModifiers::ALT), ('м', KeyModifiers::ALT), ('v', KeyModifiers::CONTROL), ('м', KeyModifiers::CONTROL), ('V', KeyModifiers::ALT | KeyModifiers::SHIFT)] {
        assert!(is_picture_key(&key(c, m)), "{c} {m:?}");
    }
    assert!(!is_picture_key(&key('v', KeyModifiers::NONE)), "typing v");
    assert!(!is_picture_key(&key('м', KeyModifiers::NONE)), "typing м");
    assert!(!is_picture_key(&key('c', KeyModifiers::CONTROL)));
}
