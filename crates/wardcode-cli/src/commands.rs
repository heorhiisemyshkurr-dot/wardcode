//! Slash commands typed into the input box.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Help,
    Plan,
    Status,
    Agents,
    Agent,
    Review,
    Test,
    Undo,
    Push,
    Pr,
    Logs,
    Budget,
    Rules,
    Memory,
    Skills,
    Diff,
    Rewind,
    Model,
    Connect,
    Language,
    New,
    Clear,
    Resume,
    Stop,
    Exit,
}

/// Name, arguments, description and command, in the order `/help` shows them.
pub const COMMANDS: [(&str, &str, &str, Command); 25] = [
    ("/help", "", "show all commands", Command::Help),
    ("/plan", "<idea>", "let the Boss write a plan before the team starts", Command::Plan),
    ("/status", "", "agents, tasks and findings of this session", Command::Status),
    ("/agents", "", "what each agent does, its model and its rights", Command::Agents),
    ("/agent", "<name>", "what one agent (boss, worker, security) did: turns, actions", Command::Agent),
    ("/review", "", "Security attacks the project again, the Boss re-checks it", Command::Review),
    ("/test", "", "run the project's tests in the Worker container", Command::Test),
    ("/diff", "[task]", "what the team changed in the project, or in one task", Command::Diff),
    ("/rewind", "", "put the project back as it was before the Worker's last turn", Command::Rewind),
    ("/undo", "", "revert the last commit WardCode made and reopen its task", Command::Undo),
    ("/push", "[new|address]", "send the project to its GitHub repository; new: make a private one", Command::Push),
    ("/pr", "", "send the work to a new branch and open a pull request on GitHub", Command::Pr),
    ("/logs", "[n]", "the last n chat messages and tool calls (default 20)", Command::Logs),
    ("/budget", "", "requests, tokens and money spent per run", Command::Budget),
    ("/rules", "", "the project rules every agent follows (WARDCODE.md)", Command::Rules),
    ("/memory", "[forget n]", "what the team remembers about this project; forget a note", Command::Memory),
    ("/skills", "[action]", "skills from GitHub the agents can use; actions: add, remove, on, off, trust, untrust", Command::Skills),
    ("/model", "", "choose the model for all agents or for one", Command::Model),
    ("/connect", "", "connect a free model provider: Groq, OpenRouter or NVIDIA", Command::Connect),
    ("/language", "[en|uk|ru|de]", "interface language: English, Українська, Русский, Deutsch", Command::Language),
    ("/new", "", "start a new session", Command::New),
    ("/clear", "", "clear the screen and start a new session", Command::Clear),
    ("/resume", "", "continue a previous session", Command::Resume),
    ("/stop", "", "stop the team now (Esc too)", Command::Stop),
    ("/exit", "", "quit WardCode", Command::Exit),
];

/// Whether the command takes text after its name.
pub fn takes_argument(c: Command) -> bool {
    COMMANDS.iter().any(|(_, args, _, cmd)| *cmd == c && !args.is_empty())
}

/// `None` for ordinary text; otherwise the command and the text after it
/// (empty if none), or an error for an unknown command.
pub fn parse(text: &str) -> Option<Result<(Command, String), String>> {
    let t = text.trim();
    if !t.starts_with('/') {
        return None;
    }
    let (name, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
    let found = COMMANDS.iter().find(|c| c.0 == name).map(|c| c.3);
    Some(match (found, name) {
        (Some(c), _) => Ok((c, rest.trim().to_string())),
        (None, "/quit") => Ok((Command::Exit, String::new())),
        (None, _) => Err(crate::i18n::trf("unknown command {name}; type /help to see the commands", &[("name", name)])),
    })
}

/// Commands whose name starts with what is typed so far (for the hints under the box).
/// Once a space is typed the hints stop: the user is writing the argument.
pub fn matching(prefix: &str) -> Vec<(&'static str, &'static str, &'static str)> {
    if !prefix.starts_with('/') || prefix.contains(char::is_whitespace) {
        return vec![];
    }
    COMMANDS.iter().filter(|c| c.0.starts_with(prefix)).map(|c| (c.0, c.1, c.2)).collect()
}

/// Tab completion: the first matching command, with a trailing space when it takes an argument.
pub fn complete(prefix: &str) -> Option<String> {
    let (name, _, _) = *matching(prefix).first()?;
    let cmd = COMMANDS.iter().find(|c| c.0 == name)?.3;
    Some(if takes_argument(cmd) { format!("{name} ") } else { name.to_string() })
}
