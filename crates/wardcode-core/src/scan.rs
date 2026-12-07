//! Rule-based checks in acceptance (D-046): they do not depend on a model's opinion.
//! A secret scan for every language, and bandit for Python code. Each issue becomes
//! an open Security finding; it closes itself once the scanner no longer sees it.
//! The secret itself is never repeated anywhere: only its kind and place.

/// Issue titles start with this, so scanner findings can be told apart.
pub const SCANNER_PREFIX: &str = "Scanner";
/// Printed once bandit is installed and runs, so "could not install" is not "no issues".
pub const BANDIT_READY: &str = "WARD-BANDIT-READY";

/// One thing a scanner found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// Also the finding title; the same issue keeps the same title.
    pub title: String,
    pub details: String,
}

fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// (kind, prefix, minimum characters after the prefix, allowed characters).
type Rule = (&'static str, &'static str, usize, fn(char) -> bool);

fn upper_or_digit(c: char) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit()
}

fn alnum(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

const RULES: [Rule; 12] = [
    ("OpenRouter API key", "sk-or-v1-", 20, token_char),
    ("Anthropic API key", "sk-ant-", 20, token_char),
    ("OpenAI API key", "sk-proj-", 20, token_char),
    ("Groq API key", "gsk_", 30, alnum),
    ("AWS access key", "AKIA", 16, upper_or_digit),
    ("GitHub token", "ghp_", 30, alnum),
    ("GitHub token", "gho_", 30, alnum),
    ("GitHub token", "ghs_", 30, alnum),
    ("GitHub token", "github_pat_", 22, token_char),
    ("Google API key", "AIza", 35, token_char),
    ("Slack token", "xoxb-", 10, token_char),
    ("Slack token", "xoxp-", 10, token_char),
];

/// Values that are clearly placeholders, not keys.
fn placeholder(value: &str) -> bool {
    let v = value.to_lowercase();
    v.contains("xxxx") || v.contains("your") || v.contains("example") || v.contains("placeholder") || v.contains("...")
}

/// Secrets written in `text`: (line number, kind). Never the secret itself.
pub fn find_secrets(text: &str) -> Vec<(usize, &'static str)> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.contains("-----BEGIN") && line.contains("PRIVATE KEY-----") {
            out.push((n + 1, "private key"));
            continue;
        }
        for (kind, prefix, min, ok) in RULES {
            let mut rest = line;
            while let Some(at) = rest.find(prefix) {
                // The prefix must start a token ("mysk-or-…" is not a key).
                let before = rest[..at].chars().next_back();
                let after = &rest[at + prefix.len()..];
                let value: String = after.chars().take_while(|c| ok(*c)).collect();
                if before.is_none_or(|c| !token_char(c)) && value.chars().count() >= min && !placeholder(&value) {
                    out.push((n + 1, kind));
                    break;
                }
                rest = &rest[at + prefix.len()..];
            }
        }
    }
    out.dedup();
    out
}

/// Issues for the secrets in one file.
pub fn secret_issues(path: &str, text: &str) -> Vec<Issue> {
    find_secrets(text)
        .into_iter()
        .map(|(line, kind)| Issue {
            title: format!("{SCANNER_PREFIX}: possible {kind} in {path}:{line}"),
            details: format!(
                "A {kind} seems to be written in {path} at line {line}. Keys must come from environment variables or a \
                 config file kept out of the project, never from the source. Remove it; if it is real, revoke it."
            ),
        })
        .collect()
}

/// The command that installs bandit if needed and checks `files` (medium severity and
/// confidence and up), one issue per line: `path:line: TEST_ID message`.
pub fn bandit_command(files: &[&str]) -> String {
    let list = files.iter().map(|f| wardcode_sandbox::shell_quote(f)).collect::<Vec<_>>().join(" ");
    format!(
        "cd {} && (python -m bandit --version >/dev/null 2>&1 || python -m pip install --user -q bandit >/dev/null 2>&1) \
         && python -m bandit --version >/dev/null 2>&1 && echo {BANDIT_READY} && python -m bandit -q -ll -ii -f custom \
         --msg-template '{{relpath}}:{{line}}: {{test_id}} {{msg}}' -- {list}",
        wardcode_sandbox::WORKSPACE
    )
}

/// Issues from bandit's output (lines after [`BANDIT_READY`]).
pub fn bandit_issues(stdout: &str) -> Vec<Issue> {
    stdout
        .lines()
        .skip_while(|l| !l.contains(BANDIT_READY))
        .skip(1)
        .filter_map(|l| {
            let (place, rest) = l.split_once(": ")?;
            let (id, msg) = rest.split_once(' ')?;
            if !(id.starts_with('B') && id[1..].chars().all(|c| c.is_ascii_digit()) && place.contains(':')) {
                return None;
            }
            Some(Issue {
                title: format!("{SCANNER_PREFIX} (bandit): {id} at {place}"),
                details: format!("bandit {id} at {place}: {}", msg.trim()),
            })
        })
        .collect()
}
