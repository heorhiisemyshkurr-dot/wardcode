//! Opening a web page in the user's default browser (e.g. the OpenRouter key page).

use std::process::{Command, Stdio};

/// Where a free OpenRouter key is created (the provider list is the one source of it).
pub const OPENROUTER_KEYS_URL: &str = wardcode_llm::providers::OPENROUTER.keys_url;

/// The program and arguments that open `url` in the default browser on this system.
pub fn open_command(url: &str) -> (&'static str, Vec<String>) {
    if cfg!(windows) {
        // `start` is a cmd built-in; the empty "" is the window title.
        ("cmd", vec!["/C".into(), "start".into(), String::new(), url.into()])
    } else if cfg!(target_os = "macos") {
        ("open", vec![url.into()])
    } else {
        ("xdg-open", vec![url.into()])
    }
}

/// Open `url` without waiting for the browser and without writing to the screen.
pub fn open(url: &str) -> std::io::Result<()> {
    let (program, args) = open_command(url);
    Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    Ok(())
}
