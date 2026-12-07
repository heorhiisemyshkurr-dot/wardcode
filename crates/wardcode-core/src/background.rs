//! Long-running commands in the background (D-066): a dev server, a watcher. Each runs in
//! its own process group in the agent's container, its output goes to a log file, and
//! the agent reads it, checks it is alive, and stops it. A run stops all of its own when
//! it ends, so nothing keeps running unseen.

use wardcode_sandbox::shell_quote;

/// Where the logs and process ids are kept in a container (writable for every role).
pub const BG_DIR: &str = "/tmp/wardcode-bg";
/// Background commands running at once, per run.
pub const MAX_BACKGROUND: usize = 5;
/// Characters of a background command's latest output shown at a time.
pub const OUTPUT_TAIL: usize = 4_000;
const STATE_MARK: &str = "WARD-BG-STATE ";

/// Start `command` in the project folder in the background as number `id`. `setsid`
/// gives it a process group of its own, so stopping it stops its children too (npm
/// starts vite); all its streams go to the log, so `docker exec` returns at once. Only
/// `setsid` goes in the background: `a && b & c` would put the whole list there, and the
/// process number would be written before the folder exists (seen on real Docker).
pub fn start_script(id: u32, command: &str) -> String {
    format!(
        "mkdir -p {BG_DIR} && cd /workspace || exit 1; \
         setsid sh -c {} > {BG_DIR}/{id}.log 2>&1 < /dev/null & echo $! > {BG_DIR}/{id}.pid",
        shell_quote(command)
    )
}

/// Whether number `id` still runs, then the end of its log. The container's first
/// process (`sleep infinity`) never reaps the dead, so an ended command stays as a zombie
/// that `kill -0` still finds (seen on real Docker): its state in /proc tells.
pub fn status_script(id: u32) -> String {
    format!(
        "P=$(cat {BG_DIR}/{id}.pid 2>/dev/null); \
         S=$(sed 's/.*) //' /proc/\"$P\"/stat 2>/dev/null | cut -c1); \
         if [ -n \"$P\" ] && [ -n \"$S\" ] && [ \"$S\" != Z ]; then echo '{STATE_MARK}running'; else echo '{STATE_MARK}ended'; fi; \
         tail -c {OUTPUT_TAIL} {BG_DIR}/{id}.log 2>/dev/null"
    )
}

/// Stop number `id` and everything it started: the signal goes to its process group
/// ("-PID"; dash's `kill` takes no "--", seen on real Docker).
pub fn stop_script(id: u32) -> String {
    format!(
        "P=$(cat {BG_DIR}/{id}.pid 2>/dev/null); \
         if [ -n \"$P\" ]; then kill -TERM -\"$P\" 2>/dev/null || kill -TERM \"$P\" 2>/dev/null; fi; true"
    )
}

/// What [`status_script`] printed: whether the command still runs, and its latest output.
pub fn parse_status(stdout: &str) -> (bool, String) {
    let (first, rest) = stdout.split_once('\n').unwrap_or((stdout, ""));
    let running = first.trim() == format!("{STATE_MARK}running");
    let output = if first.starts_with(STATE_MARK) { rest } else { stdout };
    (running, output.trim_end().to_string())
}

/// A command started in the background in this run.
#[derive(Debug, Clone)]
pub struct Background {
    pub id: u32,
    /// The container it runs in is this role's.
    pub role: wardcode_sandbox::Role,
    pub command: String,
    pub stopped: bool,
}
