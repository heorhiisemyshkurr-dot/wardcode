//! "The test must fail without the code" (D-043): before a task is accepted, its tests
//! run once more in a copy of the project with the task's code taken out. Tests that
//! still pass do not check the task, so the task is not accepted.

/// One file a task changed: its path and its text before the task (`None`: it is new).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkChange {
    pub path: String,
    pub before: Option<String>,
}

/// Where the copy without the task's code is made, inside the Worker's container.
pub const CHECK_DIR: &str = "/tmp/ward-check";
/// Printed once the copy is ready, so a broken copy is not mistaken for failing tests.
pub const READY_MARK: &str = "WARD-CHECK-READY";
/// Old texts larger than this in total are not sent (one shell command carries them).
const MAX_RESTORE_BYTES: usize = 96 * 1024;

/// Whether a path is a test: in a `test`/`tests`/`__tests__`/`spec` folder, or named
/// like `test_x.py`, `x_test.go`, `x.test.js`, `x.spec.ts`.
pub fn is_test_file(path: &str) -> bool {
    let p = path.replace('\\', "/").to_lowercase();
    if p.split('/').any(|d| matches!(d, "test" | "tests" | "__tests__" | "spec" | "specs")) {
        return true;
    }
    let name = p.rsplit('/').next().unwrap_or(&p);
    let stem = name.split('.').next().unwrap_or(name);
    stem.starts_with("test_") || stem.ends_with("_test") || name.contains(".test.") || name.contains(".spec.")
}

/// Files tools write by themselves: Python bytecode and caches, installed packages.
/// In live check 13 `__pycache__/calculator.cpython-312.pyc` counted as code without a
/// test, and `__pycache__/test_calculator…pyc` as a locked test: the Boss could not accept.
pub fn is_generated(path: &str) -> bool {
    let lower = path.replace('\\', "/").to_lowercase();
    lower.split('/').any(|d| {
        matches!(d, "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" | "node_modules" | ".venv")
            || d.ends_with(".egg-info")
    }) || lower.ends_with(".pyc")
        || lower.ends_with(".pyo")
}

/// Files that are not the task's code: the Security agent's folder, WardCode's own
/// folder and rules, documentation (no test can fail because a README changed), and
/// files tools generate.
pub fn is_infrastructure(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or("");
    let lower = path.to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    is_generated(path)
        || first == wardcode_sandbox::SECURITY_DIR
        || first == wardcode_sandbox::OWNER_DIR
        || path == wardcode_sandbox::RULES_FILE
        || first == "docs"
        || [".md", ".txt", ".rst"].iter().any(|e| name.ends_with(e))
        || name.starts_with("license")
}

/// The task's changes split into tests and code (other files are left out).
pub fn split_changes(changes: &[WorkChange]) -> (Vec<&WorkChange>, Vec<&WorkChange>) {
    let relevant: Vec<&WorkChange> = changes.iter().filter(|c| !is_infrastructure(&c.path)).collect();
    relevant.into_iter().partition(|c| is_test_file(&c.path))
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The shell command that copies the project, takes the task's code out of the copy
/// (new files deleted, changed or deleted ones put back as they were), prints
/// [`READY_MARK`] and runs the tests there. `None` when the old texts are too big to
/// send in one command.
pub fn without_code_script(code: &[&WorkChange], test_command: &str) -> Option<String> {
    script(code, test_command, false)
}

/// The same, but the task's code is taken out of the project itself, at its own path
/// (D-043, fixed after live run 4): with a copy, an installed package (`pip install -e .`)
/// or an absolute `/workspace/...` path still reached the real code, so real tests
/// "passed without the code". The caller must save a snapshot first and restore it after.
pub fn without_code_in_place_script(code: &[&WorkChange], test_command: &str) -> Option<String> {
    script(code, test_command, true)
}

fn script(code: &[&WorkChange], test_command: &str, in_place: bool) -> Option<String> {
    let restore: usize = code.iter().filter_map(|c| c.before.as_ref()).map(String::len).sum();
    if restore > MAX_RESTORE_BYTES {
        return None;
    }
    let mut s = if in_place {
        format!("set -e; cd {}", wardcode_sandbox::WORKSPACE)
    } else {
        format!(
            // The copy, not /workspace, is what Python imports here (PYTHONPATH points
            // at /workspace in the containers).
            "set -e; rm -rf {CHECK_DIR}; mkdir -p {CHECK_DIR}; cp -a {}/. {CHECK_DIR}/; cd {CHECK_DIR};              export PYTHONPATH={CHECK_DIR}",
            wardcode_sandbox::WORKSPACE
        )
    };
    for c in code {
        let path = quote(&c.path);
        match &c.before {
            None => s.push_str(&format!("; rm -f -- {path}")),
            Some(text) => {
                let dir = c.path.rsplit_once('/').map(|(d, _)| d).unwrap_or(".");
                s.push_str(&format!(
                    "; mkdir -p -- {}; printf '%s' '{}' | base64 -d > {path}",
                    quote(dir),
                    base64(text.as_bytes())
                ));
            }
        }
    }
    s.push_str(&format!("; echo {READY_MARK}; set +e; {test_command}"));
    Some(s)
}

/// Files that may name the container path honestly, because they describe a container.
fn is_container_config(path: &str) -> bool {
    let lower = path.replace('\\', "/").to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    lower.split('/').any(|d| d == ".devcontainer" || d == ".github" || d == ".gitlab")
        || name.starts_with("dockerfile")
        || name.ends_with(".dockerfile")
        || name.starts_with("docker-compose")
        || name == ".dockerignore"
        || name == ".gitlab-ci.yml"
}

/// Whether `line` names the container root itself, not a folder that merely ends in
/// the same letters: `"/workspace/main.py"` and `cd /workspace` yes, `pkg/workspaces/a`
/// and `./workspace/a` (a relative path, which is right) no.
fn names_container_root(line: &str) -> bool {
    let w = wardcode_sandbox::WORKSPACE;
    let part = |c: Option<char>| matches!(c, Some(c) if c.is_alphanumeric() || c == '-' || c == '_' || c == '.');
    let mut from = 0;
    while let Some(at) = line[from..].find(w) {
        let i = from + at;
        if !part(line[..i].chars().next_back()) && !part(line[i + w.len()..].chars().next()) {
            return true;
        }
        from = i + 1;
    }
    false
}

/// The first line of `text` that writes the container path into the project, with its
/// number (1-based) and the line itself.
///
/// Found by running a whole project end to end: the delivered tests ran
/// `python /workspace/main.py`, which exists only inside the Worker's container, so 11
/// of 49 tests failed the moment the owner ran them on their own machine. The code was
/// right; only the path was not. Nothing before this noticed, because in the container
/// everything passed.
pub fn container_path_line(path: &str, text: &str) -> Option<(usize, String)> {
    if is_container_config(path) {
        return None;
    }
    text.lines().enumerate().find_map(|(i, l)| names_container_root(l).then(|| (i + 1, l.trim().to_string())))
}

/// A Python file that holds the program's entry point and cannot be started.
///
/// `python console.py` reads the file, defines `main()` and exits: nothing runs, nothing
/// prints, the exit code is 0. Found the same way as [`container_path_line`] — by running
/// a finished project by hand — and it is the same family of defect: the code was right
/// and could not be run. 61 delivered tests passed, because every one of them did
/// `from console import main` and called it itself. Not one started the program the way
/// the customer would.
///
/// Only a top-level `def main(` counts, and only in a file that never mentions
/// `__main__`. A module written to be imported does not normally call its function
/// `main`, and the cost of being wrong is one refused submission that carries the fix in
/// its message.
pub fn unstartable_program(path: &str, text: &str) -> bool {
    let lower = path.replace('\\', "/").to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    if !name.ends_with(".py") || name == "__init__.py" || name == "setup.py" || is_test_file(path) {
        return false;
    }
    !text.contains("__main__") && text.lines().any(|l| l.starts_with("def main(") || l.starts_with("async def main("))
}

/// Whether the customer starts this file: it holds a program entry point.
///
/// This decides when a run command is required (D-085), so it is deliberately narrow —
/// only entry points that can be recognized for certain. Guessing wrong would block a
/// task that has nothing to start, and a project where nothing is recognized is simply
/// never asked for a run command.
pub fn has_entry_point(path: &str, text: &str) -> bool {
    if is_test_file(path) || is_infrastructure(path) {
        return false;
    }
    let lower = path.replace('\\', "/").to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    if name.ends_with(".py") {
        // The guard is what makes a Python file startable at all; a file that defines
        // main() without one is caught by `unstartable_program` instead.
        return text.contains("__main__");
    }
    if name.ends_with(".rs") {
        return text.lines().any(|l| l.starts_with("fn main(") || l.starts_with("pub fn main("));
    }
    if name.ends_with(".go") {
        return text.lines().any(|l| l.starts_with("func main("));
    }
    if name == "package.json" {
        return text.contains("\"start\"") || text.contains("\"bin\"");
    }
    false
}

/// What went wrong when the program was started, in a few words, or `None` if it ran.
///
/// The one thing asked of it: print something. Started with no stdin and nothing to do, a
/// program still greets, or prints its usage, or complains — and both defects that made
/// this check necessary printed **nothing at all**: tests calling `/workspace/main.py`
/// (D-077), and a file defining `main()` and never calling it (D-084), which exited 0 in
/// silence while 61 tests passed.
///
/// Lenient on purpose. Anything on stdout passes, and so does anything on stderr that is
/// not a crash before the first line of output — usage text from argparse, a log line, a
/// complaint about missing arguments are all a program that ran. A false refusal costs a
/// round of the Worker's work, so only silence and a crash count.
pub fn startup_problem(stdout: &str, stderr: &str, exit_code: i32, timed_out: bool) -> Option<String> {
    if !stdout.trim().is_empty() {
        return None;
    }
    // 124: killed by `timeout`. A program that prints nothing and keeps running has not
    // started as far as anyone watching it can tell.
    if timed_out || exit_code == 124 {
        return Some("printed nothing and was still running when it had to be stopped".into());
    }
    const CRASH: [&str; 8] = [
        "Traceback (most recent call last)",
        "ModuleNotFoundError",
        "ImportError",
        "SyntaxError",
        "IndentationError",
        "Cannot find module",
        "panicked at",
        "command not found",
    ];
    if let Some(sig) = CRASH.iter().find(|s| stderr.contains(*s)) {
        return Some(format!("failed before it printed anything ({sig})"));
    }
    if stderr.trim().is_empty() {
        return Some(format!("ended with code {exit_code} and printed nothing at all"));
    }
    None
}

/// A project name as a folder name: letters, digits, '-' and '_' only.
pub fn safe_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if s.is_empty() { "project".into() } else { s }
}

/// Whether `after` only adds lines to `before`: every old line is still there, in the
/// same order (blank lines and trailing spaces do not count). A locked test file may
/// grow this way.
pub fn only_added(before: &str, after: &str) -> bool {
    let mut now = after.lines().map(str::trim_end).filter(|l| !l.is_empty());
    before.lines().map(str::trim_end).filter(|l| !l.is_empty()).all(|old| now.any(|l| l == old))
}
