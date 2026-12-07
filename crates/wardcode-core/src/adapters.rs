//! Real implementations of the core's ports: Docker sandboxes, Git commits,
//! and limits stored in the user settings (D-014: user-adjustable).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use wardcode_git::GitRepo;
use wardcode_sandbox::docker::DockerSandbox;
use wardcode_sandbox::{ExecResult, Mode, RULES_FILE, Role, Sandbox, SandboxConfig, image_for_language};
use wardcode_store::{SessionInfo, Store};

use crate::{BoxFuture, Committer, Limits, SandboxProvider};

/// Settings keys for limits.
pub const LIMIT_KEYS: [&str; 5] = ["max_rounds", "budget_usd", "max_turns", "fallback_model", "max_task_requests"];

/// `fallback_model` value that turns the fallback off.
pub const FALLBACK_OFF: &str = "off";

/// The team model string of a `fallback_model` setting ("<provider>/<model id>"),
/// or `None` for "off".
///
/// Any known provider, not only OpenRouter. An owner whose only key is NVIDIA could
/// not name a fallback they could actually reach, so the one way out of a failing
/// model led to a provider they had no key for and the run died (D-073, D-075).
pub fn parse_fallback(value: &str) -> Result<Option<String>, String> {
    let v = value.trim();
    if v.eq_ignore_ascii_case(FALLBACK_OFF) {
        return Ok(None);
    }
    wardcode_llm::providers::team_model(v).map(Some).map_err(|_| {
        let known: Vec<&str> = wardcode_llm::providers::PROVIDERS.iter().map(|p| p.id).collect();
        format!(
            "fallback_model must be <provider>/<model id> (see `wardcode models`) or {FALLBACK_OFF};              providers: {}",
            known.join(", ")
        )
    })
}

/// Validate and save a limit setting.
pub async fn save_limit(store: &Store, key: &str, value: &str) -> Result<(), String> {
    let v = value.trim();
    match key {
        "max_rounds" | "max_turns" | "max_task_requests" => match v.parse::<u32>() {
            Ok(n) if n > 0 => {}
            _ => return Err(format!("{key} must be a whole number above 0")),
        },
        "budget_usd" => match v.parse::<f64>() {
            Ok(n) if n > 0.0 && n.is_finite() => {}
            _ => return Err("budget_usd must be a positive number".into()),
        },
        "fallback_model" => {
            parse_fallback(v)?;
        }
        _ => return Err(format!("unknown setting {key}; known: {}", LIMIT_KEYS.join(", "))),
    }
    store.set_setting(key, v).await.map_err(|e| e.to_string())
}

/// Limits with the user's saved overrides applied.
pub async fn load_limits(store: &Store) -> Result<Limits, String> {
    let mut l = Limits::default();
    let get = |k: &'static str| async move { store.get_setting(k).await.map_err(|e| e.to_string()) };
    if let Some(v) = get("max_rounds").await? {
        l.max_rounds = v.parse().map_err(|_| format!("bad saved max_rounds: {v}"))?;
    }
    if let Some(v) = get("budget_usd").await? {
        l.budget_usd = v.parse().map_err(|_| format!("bad saved budget_usd: {v}"))?;
    }
    if let Some(v) = get("max_turns").await? {
        l.max_turns = v.parse().map_err(|_| format!("bad saved max_turns: {v}"))?;
    }
    if let Some(v) = get("max_task_requests").await? {
        l.max_task_requests = v.parse().map_err(|_| format!("bad saved max_task_requests: {v}"))?;
    }
    if let Some(v) = get("fallback_model").await? {
        l.fallback_model = parse_fallback(&v)?;
    }
    Ok(l)
}

/// Docker-safe project identifier: lowercase ASCII letters, digits and dashes.
pub fn project_slug(name: &str, id: &str) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let s = s.trim_matches('-').chars().take(30).collect::<String>();
    let base = if s.is_empty() { "project".to_string() } else { s };
    format!("{base}-{}", id.to_ascii_lowercase())
}

/// Starts the three Docker containers once the language is known (P-14).
pub struct DockerProvider {
    pub slug: String,
    pub project_dir: PathBuf,
    pub mode: Mode,
    pub command_timeout: Duration,
}

impl SandboxProvider for DockerProvider {
    fn start(&self, language: &str) -> BoxFuture<'_, Result<Arc<dyn Sandbox>, String>> {
        let cfg = SandboxConfig {
            slug: self.slug.clone(),
            project_dir: self.project_dir.clone(),
            mode: self.mode,
            image: image_for_language(language).to_string(),
            extra_mounts: vec![],
            // The owner's rules and project skills: agents read them, never change them.
            read_only_files: [RULES_FILE, wardcode_sandbox::OWNER_DIR]
                .into_iter()
                .filter(|f| self.project_dir.join(f).exists())
                .map(String::from)
                .collect(),
            user: wardcode_sandbox::default_user(&self.project_dir),
            home_dir: wardcode_sandbox::default_home_dir(&self.slug),
        };
        let timeout = self.command_timeout;
        let bootstrap = wardcode_sandbox::bootstrap_command(language);
        Box::pin(async move {
            let sb = DockerSandbox::new(cfg, timeout);
            sb.start().await.map_err(|e| e.to_string())?;
            // Best effort: without network the agents can still install it themselves.
            if let Some(cmd) = bootstrap {
                let _ = sb.exec(Role::Worker, cmd).await;
            }
            Ok(Arc::new(sb) as Arc<dyn Sandbox>)
        })
    }
}

/// What is needed to start a team on a new project.
pub struct SessionOptions {
    pub name: String,
    pub project_dir: PathBuf,
    pub mode: Mode,
    pub models: crate::RoleModels,
    /// (provider id, key) for every provider with a key (D-036).
    pub keys: Vec<(String, String)>,
    pub limits: Limits,
    pub coauthor: String,
    /// Continue this existing session (project id) instead of starting a new one.
    pub resume: Option<String>,
    /// Full run, plan only (`/plan`) or review (`/review`).
    pub kind: crate::RunKind,
    /// Strong and fast models (D-032); `None` = every agent uses its own model.
    pub routing: Option<crate::routing::Routing>,
    /// Skills installed for all projects (D-035); project skills come from the project folder.
    pub skills_dir: Option<PathBuf>,
    /// Nobody is at the screen to answer: `wardcode run` without a terminal.
    ///
    /// The Boss then has no `ask_customer`, because asking would end the run with a
    /// question nobody will ever read. It decides the unclear things itself and
    /// writes down what it chose.
    pub unattended: bool,
}

/// Fails with a user-facing message when Docker is missing or not running.
pub async fn check_docker() -> Result<(), String> {
    wardcode_sandbox::docker::docker_available().await.map_err(|e| {
        format!("{e}. WardCode runs agents only inside Docker (D-007): install and start Docker Desktop")
    })
}

/// Wire the real components: checks Docker, creates the project folder, its
/// Git repository and database record, and returns a team ready to run.
pub async fn build_team(
    store: &Store,
    opts: SessionOptions,
    events: tokio::sync::mpsc::UnboundedSender<crate::Event>,
) -> Result<crate::Team, String> {
    // A talk needs no container, so it must not be stopped by Docker: today that
    // check is the first thing a cold start trips over, and the customer can just as
    // well work out what they want while Docker is still coming up.
    if opts.kind != crate::RunKind::Talk {
        check_docker().await?;
    }
    std::fs::create_dir_all(&opts.project_dir).map_err(|e| e.to_string())?;
    let project_dir = plain_path(opts.project_dir.canonicalize().map_err(|e| e.to_string())?);
    let project = match &opts.resume {
        Some(id) => id.clone(),
        None => store
            .create_project(&opts.name, &project_dir.to_string_lossy(), opts.mode.id())
            .await
            .map_err(|e| e.to_string())?,
    };
    let committer = GitCommitter::init(&project_dir, &opts.coauthor).await?;
    let kind = opts.kind;
    let rules = crate::rules::read_rules(&project_dir)?;
    let skills = crate::skills::active_skills(opts.skills_dir.as_deref(), &project_dir);
    let trusted = store.get_setting(crate::skills::TRUSTED_SETTING).await.ok().flatten();
    let hub = crate::skills::SkillHub {
        global: opts.skills_dir.clone(),
        project: project_dir.clone(),
        cache: match &opts.skills_dir {
            Some(d) => d.with_file_name("skill-catalogs"),
            None => std::env::temp_dir().join("wardcode-skill-catalogs"),
        },
        trusted: crate::skills::trusted_repos(trusted.as_deref()),
    };
    let provider = DockerProvider {
        slug: project_slug(&opts.name, &project),
        project_dir,
        mode: opts.mode,
        command_timeout: Duration::from_secs(300),
    };
    let llm = wardcode_llm::providers::MultiClient::new(&opts.keys);
    // External MCP servers the owner set up and granted to a role. A server that
    // will not start is reported and skipped, never a reason not to run.
    let (mcp, mcp_problems) = crate::mcp::connect_all(store).await;
    for problem in &mcp_problems {
        let _ = events.send(crate::Event::Note(format!("MCP: {problem}")));
    }
    let team = crate::Team::new(
        Arc::new(llm),
        Arc::new(provider),
        Arc::new(committer),
        store.clone(),
        project,
        crate::TeamConfig { models: opts.models, limits: opts.limits },
        events,
    )
    .with_kind(kind)
    .with_rules(rules)
    .with_routing(opts.routing)
    .with_skills(skills)
    .with_skill_hub(hub)
    .with_mcp(mcp)
    .with_unattended(opts.unattended);
    match opts.resume {
        Some(_) => team.restore().await,
        None => Ok(team),
    }
}

fn mode_of(session: &SessionInfo) -> Mode {
    if session.mode == "maximum" { Mode::Maximum } else { Mode::Standard }
}

/// `/test`: run the project's test command in its Worker container, outside a team run.
/// Containers of the project are reused or started like in a run (P-13).
/// Without a saved test command, the command is guessed from the project files.
pub async fn run_project_tests(store: &Store, session: &SessionInfo) -> Result<(String, ExecResult), String> {
    // A folder without a session has no row in the database: that is not an error here.
    let state = store.project_state(&session.id).await.ok();
    let saved = state.as_ref().and_then(|s| s.test_command.clone());
    let detected = detect_tests(Path::new(&session.path));
    let (language, command) = match (saved, detected) {
        (Some(cmd), d) => {
            let lang = state.as_ref().and_then(|s| s.language.clone());
            (lang.or_else(|| d.map(|(l, _)| l.to_string())).unwrap_or_else(|| "other".into()), cmd)
        }
        (None, Some((lang, cmd))) => (lang.to_string(), cmd.to_string()),
        (None, None) => {
            return Err("no test command yet: no Cargo.toml, package.json, go.mod or Python project here, \
                        and the Worker has not set one"
                .into());
        }
    };
    check_docker().await?;
    let provider = DockerProvider {
        slug: project_slug(&session.name, &session.id),
        project_dir: PathBuf::from(&session.path),
        mode: mode_of(session),
        command_timeout: Duration::from_secs(300),
    };
    let sandbox = provider.start(&language).await?;
    let result = sandbox.exec(Role::Worker, &command).await.map_err(|e| e.to_string())?;
    // `/test` started the containers, so `/test` stops them again (D-089): outside a run
    // nothing else is going to.
    let _ = sandbox.stop().await;
    Ok((command, result))
}

/// The language and test command of a project, guessed from its files.
pub fn detect_tests(dir: &Path) -> Option<(&'static str, &'static str)> {
    let has = |f: &str| dir.join(f).is_file();
    if has("Cargo.toml") {
        Some(("rust", "cargo test"))
    } else if has("package.json") {
        Some(("node", "npm test"))
    } else if has("go.mod") {
        Some(("go", "go test ./..."))
    } else if ["pyproject.toml", "setup.py", "pytest.ini", "requirements.txt"].iter().any(|f| has(f)) {
        Some(("python", "python -m pytest"))
    } else {
        None
    }
}

/// The current folder as a session when the team has not worked there yet, so commands
/// that need no model (`/status`, `/logs`, `/budget`, `/test`, `/undo`) still work.
/// It is not saved; its id is stable per folder, so Docker containers are reused.
pub fn folder_session(dir: &Path, maximum: bool, now: i64) -> SessionInfo {
    let path = session_path(dir);
    // FNV-1a: stable across Rust versions, unlike the std hasher.
    let hash = path.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    SessionInfo {
        id: format!("dir{hash:016x}"),
        name: dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "project".into()),
        path,
        mode: if maximum { "maximum" } else { "standard" }.into(),
        created_at: now,
        idea: String::new(),
        title: String::new(),
        tasks_done: 0,
        tasks_total: 0,
    }
}

/// `/undo`: revert the last commit WardCode made in the project and reopen its task.
/// Refuses commits that WardCode did not make. Returns a line for the user.
pub async fn undo_last_commit(store: &Store, session: &SessionInfo, coauthor: &str) -> Result<String, String> {
    let repo = GitRepo::new(Path::new(&session.path), coauthor);
    let Some((hash, message)) = repo.last_commit().await.map_err(|e| e.to_string())? else {
        return Err("nothing to undo: the project has no commits yet".into());
    };
    if !message.contains(&format!("Co-Authored-By: {coauthor}")) {
        return Err(format!("the last commit {hash} was not made by WardCode, so it is left alone"));
    }
    let undo = repo.revert_last().await.map_err(|e| e.to_string())?;
    let subject = message.lines().next().unwrap_or_default().to_string();
    // "Task 3: title" → task 3 goes back to pending so the team redoes it.
    let task_id = subject
        .strip_prefix("Task ")
        .and_then(|rest| rest.split(':').next())
        .and_then(|id| id.trim().parse::<i64>().ok());
    let mut line = format!("Undid {hash} \"{subject}\" with commit {undo}.");
    if let Some(id) = task_id {
        let tasks = store.tasks(&session.id).await.map_err(|e| e.to_string())?;
        if let Some(t) = tasks.iter().find(|t| t.id == id) {
            store.update_task(t.id, "pending", t.rounds).await.map_err(|e| e.to_string())?;
            line.push_str(&format!(" Task #{id} is open again."));
        }
    }
    Ok(line)
}

/// The form of `dir` under which sessions are stored (the project path in the database).
pub fn session_path(dir: &Path) -> String {
    plain_path(dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf())).to_string_lossy().to_string()
}

/// A canonical Windows path without the `\\?\` prefix that `canonicalize` adds:
/// `\\?\C:\x` → `C:\x`, `\\?\UNC\srv\x` → `\\srv\x`. Other paths are unchanged.
pub fn plain_path(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => p,
    }
}

/// Commits accepted tasks in the project repository with the WardCode co-author (D-012).
pub struct GitCommitter {
    repo: GitRepo,
}

impl GitCommitter {
    pub async fn init(dir: &Path, coauthor: &str) -> Result<Self, String> {
        let repo = GitRepo::new(dir, coauthor);
        repo.init().await.map_err(|e| e.to_string())?;
        Ok(Self { repo })
    }
}

impl Committer for GitCommitter {
    fn commit(&self, summary: &str) -> BoxFuture<'_, Result<Option<String>, String>> {
        let summary = summary.to_string();
        Box::pin(async move { self.repo.commit_all(&summary).await.map_err(|e| e.to_string()) })
    }

    fn snapshot(&self, name: &str) -> BoxFuture<'_, Result<Option<String>, String>> {
        let name = name.to_string();
        Box::pin(async move { self.repo.snapshot(&name).await.map(Some).map_err(|e| e.to_string()) })
    }

    fn restore_snapshot(&self, name: &str) -> BoxFuture<'_, Result<(), String>> {
        let name = name.to_string();
        Box::pin(async move { self.repo.restore_snapshot(&name).await.map_err(|e| e.to_string()) })
    }

    fn changes(&self) -> BoxFuture<'_, Result<Option<Vec<crate::verify::WorkChange>>, String>> {
        Box::pin(async move {
            let list = self.repo.changes_since_head().await.map_err(|e| e.to_string())?;
            Ok(Some(list.into_iter().map(|(path, before)| crate::verify::WorkChange { path, before }).collect()))
        })
    }
}
