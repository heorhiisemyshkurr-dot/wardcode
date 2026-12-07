use wardcode_cli::commands::{COMMANDS, Command, complete, matching, parse, takes_argument};

fn cmd(text: &str) -> Command {
    parse(text).unwrap().unwrap().0
}

#[test]
fn plain_text_is_not_a_command() {
    assert_eq!(parse("build a calculator"), None);
}

#[test]
fn every_command_is_parsed() {
    for (name, _, _, c) in COMMANDS {
        assert_eq!(cmd(name), c, "{name}");
    }
    assert_eq!(cmd(" /resume "), Command::Resume);
    assert_eq!(cmd("/quit"), Command::Exit);
}

#[test]
fn the_requested_commands_exist() {
    for name in ["/plan", "/status", "/agents", "/review", "/undo", "/test", "/logs", "/model", "/budget", "/clear", "/resume", "/help"] {
        assert!(COMMANDS.iter().any(|c| c.0 == name), "{name}");
    }
}

#[test]
fn arguments_are_passed_on() {
    assert_eq!(parse("/plan  a CLI calculator ").unwrap().unwrap(), (Command::Plan, "a CLI calculator".to_string()));
    assert_eq!(parse("/logs 50").unwrap().unwrap(), (Command::Logs, "50".to_string()));
    assert_eq!(parse("/status").unwrap().unwrap(), (Command::Status, String::new()));
    assert!(takes_argument(Command::Plan) && takes_argument(Command::Logs));
    assert!(!takes_argument(Command::Status));
}

#[test]
fn unknown_command_is_an_error() {
    assert!(parse("/fly away").unwrap().unwrap_err().contains("/fly"));
}

#[test]
fn hint_matches_by_prefix_and_stops_at_the_argument() {
    let names: Vec<&str> = matching("/re").iter().map(|c| c.0).collect();
    assert_eq!(names, ["/review", "/rewind", "/resume"]);
    assert_eq!(matching("/").len(), COMMANDS.len());
    assert!(matching("hello").is_empty());
    assert!(matching("/plan my idea").is_empty());
}

#[test]
fn tab_completes_the_first_match() {
    assert_eq!(complete("/st").as_deref(), Some("/status"));
    assert_eq!(complete("/pl").as_deref(), Some("/plan "), "a command with an argument gets a space");
    assert_eq!(complete("/zzz"), None);
    assert_eq!(complete("text"), None);
}

#[test]
fn rules_command_exists() {
    assert_eq!(parse("/rules").unwrap().unwrap(), (Command::Rules, String::new()));
    assert_eq!(complete("/ru").as_deref(), Some("/rules"));
}

#[test]
fn diff_takes_an_optional_task() {
    assert_eq!(parse("/diff").unwrap().unwrap(), (Command::Diff, String::new()));
    assert_eq!(parse("/diff 3").unwrap().unwrap(), (Command::Diff, "3".to_string()));
    assert!(takes_argument(Command::Diff));
}

#[test]
fn memory_command_takes_forget() {
    assert_eq!(parse("/memory").unwrap().unwrap(), (Command::Memory, String::new()));
    assert_eq!(parse("/memory forget 3").unwrap().unwrap(), (Command::Memory, "forget 3".to_string()));
}

#[test]
fn skills_command_takes_its_options() {
    assert_eq!(parse("/skills").unwrap().unwrap(), (Command::Skills, String::new()));
    assert_eq!(parse("/skills add obra/superpowers").unwrap().unwrap(), (Command::Skills, "add obra/superpowers".to_string()));
    assert_eq!(complete("/sk").as_deref(), Some("/skills "));
}

#[test]
fn rewind_command_exists() {
    assert_eq!(parse("/rewind").unwrap().unwrap(), (Command::Rewind, String::new()));
    assert!(!takes_argument(Command::Rewind));
}
