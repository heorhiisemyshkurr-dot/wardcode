//! WardCode Docker sandbox (D-007, D-020).
//!
//! Three containers per project, one per role, all sharing the project folder:
//! - Worker: project mounted read-write;
//! - Boss: project mounted read-only;
//! - Security: project read-only plus `security-reports/` read-write.
//!
//! The read-only mounts are enforced by Docker, so root inside a container
//! (Maximum mode) cannot bypass them. Containers never receive environment
//! variables, so WardCode API keys never enter them (D-022).
//! Docker is driven through its command-line program (DL-02).

pub mod docker;
pub mod screen;

use std::path::PathBuf;

/// Agent role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Boss,
    Worker,
    Security,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Boss, Role::Worker, Role::Security];

    pub fn id(self) -> &'static str {
        match self {
            Role::Boss => "boss",
            Role::Worker => "worker",
            Role::Security => "security",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        match s.trim().to_lowercase().as_str() {
            "boss" => Some(Role::Boss),
            "worker" => Some(Role::Worker),
            "security" => Some(Role::Security),
            _ => None,
        }
    }
}

/// Permission mode (D-007).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Files and terminal in the container, full internet, no root.
    Standard,
    /// Plus root, extra host folders and a shared network for services.
    Maximum,
}

impl Mode {
    pub fn id(self) -> &'static str {
        match self {
            Mode::Standard => "standard",
            Mode::Maximum => "maximum",
        }
    }
}

/// An extra host folder chosen by the user (Maximum mode only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraMount {
    pub host: PathBuf,
    pub target: String,
    pub read_only: bool,
}

/// Everything needed to start a project's containers.
#[derive(Debug, Clone)]
pub struct SandboxConfig {
    /// Short project identifier used in container names.
    pub slug: String,
    /// Project folder on the host.
    pub project_dir: PathBuf,
    pub mode: Mode,
    pub image: String,
    pub extra_mounts: Vec<ExtraMount>,
    /// Project files mounted read-only even in the Worker container (e.g. `WARDCODE.md`),
    /// so no agent can change them, not even with a shell command.
    pub read_only_files: Vec<String>,
    /// `uid:gid` for Standard mode (no root). See [`default_user`].
    pub user: String,
    /// Host folder shared as the agents' home in Standard mode: the Worker writes it,
    /// the Boss and Security read it. Without it each container had its own home, and
    /// the Boss could not run the pytest the Worker installed (live check 10).
    pub home_dir: Option<PathBuf>,
}

/// Where a project's shared agent home lives on the host: `<data dir>/wardcode/homes/<slug>`.
pub fn default_home_dir(slug: &str) -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("wardcode").join("homes").join(slug))
}

/// User for Standard-mode containers: the owner of the project folder on
/// Unix (so the Worker can write it), `1000:1000` elsewhere (Docker Desktop
/// on Windows maps file ownership itself).
pub fn default_user(project_dir: &std::path::Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(project_dir) {
            return format!("{}:{}", m.uid(), m.gid());
        }
    }
    let _ = project_dir;
    "1000:1000".to_string()
}

/// Errors from the sandbox.
#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("invalid path \"{0}\": use a relative path inside the project")]
    InvalidPath(String),
    #[error("role {role} may not write \"{path}\"")]
    Forbidden { role: &'static str, path: String },
    #[error("docker is not available: {0}")]
    DockerUnavailable(String),
    #[error("docker command failed: {0}")]
    Docker(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Result of a command run in a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

impl ExecResult {
    pub fn success(&self) -> bool {
        self.exit_code == 0 && !self.timed_out
    }
}

pub const WORKSPACE: &str = "/workspace";
/// Home folder of the agents in Standard mode. Images have `/` or a root-owned home,
/// so without this `pip install`, `npm` caches and the like fail for a non-root user.
pub const AGENT_HOME: &str = "/tmp/home";
/// Version of how containers are made. A container made by an older WardCode
/// (another version label) is made again on the next start.
pub const CONTAINER_VERSION: &str = "5";
/// Security's own folder in the project. The dash keeps it from ever looking like a
/// Python package: a plain `security/` next to `calc/` made setuptools refuse the build
/// ("multiple top-level packages") and cost the Worker 8 turns (live check 11).
pub const SECURITY_DIR: &str = "security-reports";
/// The owner's project rules for the whole team. Agents can read it, never change it.
pub const RULES_FILE: &str = "WARDCODE.md";
/// WardCode's own folder in a project (project skills live here). Read-only for agents.
pub const OWNER_DIR: &str = ".wardcode";

pub fn container_name(slug: &str, role: Role) -> String {
    format!("wardcode-{slug}-{}", role.id())
}

pub fn network_name(slug: &str) -> String {
    format!("wardcode-{slug}-net")
}

/// How long `docker stop` waits for a container to leave on its own before killing it.
///
/// The containers run `sleep infinity`, which has nothing to save and does not leave on
/// SIGTERM, so the whole wait is spent on nothing. Measured on this machine (Docker
/// 29.9.3, one container, one measurement each): 1.5 s with this one second, 3.6 s with
/// the default ten.
pub const STOP_GRACE_SECS: u32 = 1;

/// Arguments for `docker stop` of one container: it keeps the container and everything
/// installed in it, so the next start is the same container again (D-089).
pub fn stop_args(container: &str) -> Vec<String> {
    vec!["stop".into(), "--time".into(), STOP_GRACE_SECS.to_string(), container.into()]
}

/// Every container of a project, the screen one included: what a finished run stops.
pub fn all_container_names(slug: &str) -> Vec<String> {
    Role::ALL
        .iter()
        .map(|r| container_name(slug, *r))
        .chain(std::iter::once(screen::screen_container_name(slug)))
        .collect()
}

fn bind(source: &std::path::Path, target: &str, read_only: bool) -> String {
    let mut s = format!("type=bind,source={},target={target}", source.display());
    if read_only {
        s.push_str(",readonly");
    }
    s
}

/// Arguments for `docker run` that start the container of `role`.
pub fn run_args(cfg: &SandboxConfig, role: Role) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        container_name(&cfg.slug, role),
        "--label".into(),
        format!("wardcode.project={}", cfg.slug),
        "--label".into(),
        format!("wardcode.role={}", role.id()),
        "--label".into(),
        format!("wardcode.version={CONTAINER_VERSION}"),
        "-w".into(),
        WORKSPACE.into(),
    ];
    let project_read_only = role != Role::Worker;
    a.push("--mount".into());
    a.push(bind(&cfg.project_dir, WORKSPACE, project_read_only));
    if role == Role::Worker {
        // A read-only bind over a file inside the read-write project keeps it read-only.
        for f in &cfg.read_only_files {
            a.push("--mount".into());
            a.push(bind(&cfg.project_dir.join(f), &format!("{WORKSPACE}/{f}"), true));
        }
    }
    if role == Role::Security {
        a.push("--mount".into());
        a.push(bind(
            &cfg.project_dir.join(SECURITY_DIR),
            &format!("{WORKSPACE}/{SECURITY_DIR}"),
            false,
        ));
    }
    // The project folder is importable for Python in every mode: plain `pytest` does not
    // add it (only `python -m pytest` does), and agents went round in circles on
    // "No module named 'calc'" while the code was fine (live check 8).
    a.push("-e".into());
    a.push(format!("PYTHONPATH={WORKSPACE}"));
    match cfg.mode {
        Mode::Standard => {
            a.push("--user".into());
            a.push(cfg.user.clone());
            if let Some(home) = &cfg.home_dir {
                a.push("--mount".into());
                a.push(bind(home, AGENT_HOME, role != Role::Worker));
            }
            // A writable home, and its user-level tools on the PATH (pip install --user).
            for env in [
                format!("HOME={AGENT_HOME}"),
                format!("PYTHONUSERBASE={AGENT_HOME}/.local"),
                format!("NPM_CONFIG_PREFIX={AGENT_HOME}/.npm-global"),
                format!("PATH={AGENT_HOME}/.local/bin:{AGENT_HOME}/.npm-global/bin:/usr/local/cargo/bin:/usr/local/go/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"),
            ] {
                a.push("-e".into());
                a.push(env);
            }
        }
        Mode::Maximum => {
            a.push("--network".into());
            a.push(network_name(&cfg.slug));
            a.push("--network-alias".into());
            a.push(role.id().into());
            for m in &cfg.extra_mounts {
                a.push("--mount".into());
                a.push(bind(&m.host, &m.target, m.read_only));
            }
        }
    }
    a.push(cfg.image.clone());
    a.push("sleep".into());
    a.push("infinity".into());
    a
}

/// `s` as one word for `sh`, whatever it contains.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Arguments for `docker exec` running `command` through `sh` in the workspace.
pub fn exec_args(container: &str, command: &str) -> Vec<String> {
    // Tools a Node project installs (vitest, vite, tsc) are found as in `npm run`: the
    // test command "vitest run" failed acceptance with "not found" (live). Last on the
    // PATH, so a package cannot replace a system command.
    let command = format!("PATH=\"$PATH:{WORKSPACE}/node_modules/.bin\"; export PATH; {command}");
    vec![
        "exec".into(),
        "-w".into(),
        WORKSPACE.into(),
        container.into(),
        "sh".into(),
        "-c".into(),
        command,
    ]
}

/// Validate a project-relative path and normalize it to forward slashes.
pub fn validate_rel_path(path: &str) -> Result<String, SandboxError> {
    let bad = || SandboxError::InvalidPath(path.to_string());
    let p = path.trim().replace('\\', "/");
    // Models often write the full path in the container: "/workspace/calc.py" is "calc.py".
    let p = p.strip_prefix(&format!("{WORKSPACE}/")).map(String::from).unwrap_or(p);
    if p.is_empty() || p.starts_with('/') || p.contains(':') {
        return Err(bad());
    }
    let mut parts = Vec::new();
    for part in p.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(bad()),
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err(bad());
    }
    Ok(parts.join("/"))
}

/// Whether `role` may write `path` (already validated). Mirrors the mounts.
pub fn can_write(role: Role, path: &str) -> bool {
    // Windows and macOS folders ignore case, so "wardcode.md" is the same file.
    if path.eq_ignore_ascii_case(RULES_FILE) {
        return false;
    }
    let first = path.split('/').next().unwrap_or_default();
    if first.eq_ignore_ascii_case(OWNER_DIR) {
        return false;
    }
    match role {
        Role::Worker => true,
        Role::Security => path.starts_with(&format!("{SECURITY_DIR}/")),
        Role::Boss => false,
    }
}

/// Official image for the project language (P-14), fallback DL-04.
pub fn image_for_language(language: &str) -> &'static str {
    match language.trim().to_lowercase().as_str() {
        "node" | "nodejs" | "javascript" | "js" | "typescript" | "ts" | "html" | "web" | "css" => "node:22",
        "python" | "py" => "python:3.12",
        "rust" => "rust:1",
        "go" | "golang" => "golang:1",
        // Anything else ("other", a web page…) gets Node and Python too (the Node image has
        // python3): on a bare Debian image a web calculator was written in Perl, the only
        // language there, and its tests never passed.
        _ => "node:22",
    }
}

/// What the Worker installs into the shared home right after the containers start, so
/// no agent's first turns go to "pytest: not found": the Python image has no pytest,
/// and in every live check the first runs of the tests ended with exit 127. `None` when
/// the language needs nothing.
pub fn bootstrap_command(language: &str) -> Option<&'static str> {
    match image_for_language(language) {
        "python:3.12" => Some("python -m pip install --user --quiet --disable-pip-version-check pytest"),
        _ => None,
    }
}

pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// What the core needs from a sandbox. The real implementation is
/// [`docker::DockerSandbox`]; tests use scripted fakes.
pub trait Sandbox: Send + Sync {
    fn exec(&self, role: Role, command: &str) -> BoxFuture<'_, Result<ExecResult, SandboxError>>;
    fn read_file(&self, role: Role, path: &str) -> BoxFuture<'_, Result<String, SandboxError>>;
    fn write_file(
        &self,
        role: Role,
        path: &str,
        content: &str,
    ) -> BoxFuture<'_, Result<(), SandboxError>>;
    fn list_files(&self, role: Role) -> BoxFuture<'_, Result<Vec<String>, SandboxError>>;
    /// The run is over: stop the containers but keep them, so the next run of this
    /// project starts the same ones (D-089). Removing them stays a command of the
    /// user's (P-13). A sandbox without containers has nothing to stop.
    fn stop(&self) -> BoxFuture<'_, Result<(), SandboxError>> {
        Box::pin(async { Ok(()) })
    }
    /// Start the app on the screen, do the actions, take a screenshot (`look`).
    fn look(&self, _req: &screen::LookRequest) -> BoxFuture<'_, Result<screen::Screenshot, SandboxError>> {
        Box::pin(async { Err(SandboxError::Docker("this sandbox has no screen".into())) })
    }
}
