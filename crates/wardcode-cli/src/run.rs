//! `wardcode run` and plain `wardcode`: shared setup and the plain-text mode.
//! The live screen is in [`crate::app`].

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use wardcode_core::routing::Routing;
use wardcode_core::adapters::{SessionOptions, build_team, check_docker, load_limits, project_slug};
use wardcode_core::{Limits, RoleModels};
use wardcode_llm::providers::{OPENROUTER, PROVIDERS, split_team_model, team_model};
use wardcode_sandbox::{Mode, Role};
use wardcode_store::Store;
use tokio::sync::{mpsc, watch};

use crate::keys::find_key;
use crate::view::{BannerInfo, Style, banner, format_event, report_box};

/// Model used when neither `--model` nor a saved one is given.
pub const DEFAULT_MODEL: &str = "openrouter/openrouter/free";
/// Setting that remembers the last chosen model.
pub const MODEL_SETTING: &str = "default_model";
pub const IDEA_HINT: &str = "What should the team build?";
/// Everything is optional: plain `wardcode` asks for the idea and picks the rest.
#[derive(Default)]
pub struct RunArgs {
    pub idea: Option<String>,
    pub dir: Option<PathBuf>,
    pub model: Option<String>,
    pub boss_model: Option<String>,
    pub worker_model: Option<String>,
    pub security_model: Option<String>,
    pub maximum: bool,
}

/// Turn a `provider/model` spec into the model string the team uses (D-036):
/// OpenRouter ids as they are, other providers as `groq:<id>`.
pub fn model_id(spec: &str) -> Result<String> {
    Ok(team_model(spec)?)
}

/// Colors and the input box only in a real terminal without `NO_COLOR`.
pub fn interactive(stdout_tty: bool, stdin_tty: bool, no_color: Option<String>) -> bool {
    stdout_tty && stdin_tty && no_color.is_none_or(|v| v.is_empty())
}

/// `--model`, else the last used model, else [`DEFAULT_MODEL`].
pub fn pick_model(flag: Option<String>, saved: Option<String>) -> String {
    flag.or(saved).unwrap_or_else(|| DEFAULT_MODEL.to_string())
}

/// True when agents should not write straight into `cwd`: the home folder or a drive root.
fn needs_own_folder(cwd: &Path, home: Option<&Path>) -> bool {
    cwd.parent().is_none() || home.is_some_and(|h| h == cwd)
}

/// Project folder for plain `wardcode`: the current folder, or a new
/// `~/wardcode-projects/<idea>-N` when started in the home folder or a drive root.
pub fn project_dir(cwd: &Path, home: Option<&Path>, idea: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    if !needs_own_folder(cwd, home) {
        return cwd.to_path_buf();
    }
    let base = home.unwrap_or(cwd).join("wardcode-projects");
    (1..)
        .map(|n| base.join(project_slug(idea, &n.to_string())))
        .find(|p| !exists(p))
        .expect("an unused folder name exists")
}

/// What both modes need before the team can start.
pub struct Prepared {
    pub model_spec: String,
    pub models: RoleModels,
    /// (provider id, key) for every provider with a key; empty until the user adds one
    /// (`/connect` or `wardcode auth login`).
    pub keys: Vec<(String, String)>,
    pub limits: Limits,
    /// Strong/fast model routing (D-032), once the user chose either model.
    pub routing: Option<Routing>,
    /// Skills installed for all projects (D-035): next to the database.
    pub skills_dir: PathBuf,
    pub coauthor: String,
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
}

impl Prepared {
    /// Folder shown in the banner before the idea is known.
    pub fn shown_dir(&self, dir: Option<&Path>) -> String {
        match dir {
            Some(d) => d.display().to_string(),
            None if needs_own_folder(&self.cwd, self.home.as_deref()) => format!(
                "{} ({})",
                self.home.as_deref().unwrap_or(&self.cwd).join("wardcode-projects").display(),
                crate::i18n::tr("named after your idea")
            ),
            None => self.cwd.display().to_string(),
        }
    }

    /// Where a new session for `idea` lives.
    pub fn new_project_dir(&self, dir: Option<&Path>, idea: &str) -> PathBuf {
        match dir {
            Some(d) => d.to_path_buf(),
            None => project_dir(&self.cwd, self.home.as_deref(), idea, |p| p.exists()),
        }
    }
}

/// The same model for every role unless a role has its own.
pub fn role_models(model_spec: &str, a: &RunArgs) -> Result<RoleModels> {
    let base = model_id(model_spec)?;
    let pick = |o: &Option<String>| -> Result<String> {
        match o { Some(m) => model_id(m), None => Ok(base.clone()) }
    };
    Ok(RoleModels { boss: pick(&a.boss_model)?, worker: pick(&a.worker_model)?, security: pick(&a.security_model)? })
}

/// Settings that keep a model for one agent (`/model` → one agent). Empty means "use the common model".
pub const ROLE_MODEL_KEYS: [(Role, &str); 3] =
    [(Role::Boss, "model_boss"), (Role::Worker, "model_worker"), (Role::Security, "model_security")];

/// The provider-side model id an agent uses.
pub fn model_of(m: &RoleModels, role: Role) -> &str {
    match role {
        Role::Boss => &m.boss,
        Role::Worker => &m.worker,
        Role::Security => &m.security,
    }
}

pub fn set_model(m: &mut RoleModels, role: Role, model: String) {
    match role {
        Role::Boss => m.boss = model,
        Role::Worker => m.worker = model,
        Role::Security => m.security = model,
    }
}

/// Where skills for all projects are kept: `skills/` next to the database.
pub fn skills_dir() -> Result<PathBuf> {
    let db = wardcode_store::default_db_path()?;
    Ok(db.parent().map(|p| p.join("skills")).unwrap_or_else(|| PathBuf::from("skills")))
}

/// Setting that keeps the models chosen automatically for a provider: "strong fast" specs (D-037).
pub fn auto_model_key(provider: &str) -> String {
    format!("auto_model_{provider}")
}

/// Settings of the two routing models (`/model` → Routing), as `openrouter/<id>`.
pub const STRONG_SETTING: &str = "model_strong";
pub const FAST_SETTING: &str = "model_fast";

/// Routing from the two saved models. `None` until either is chosen; the other one
/// is then the common model. `pinned` are agents with a model of their own.
pub fn routing_from(strong: Option<&str>, fast: Option<&str>, common: &str, pinned: Vec<Role>) -> Result<Option<Routing>> {
    let strong = strong.map(str::trim).filter(|s| !s.is_empty());
    let fast = fast.map(str::trim).filter(|s| !s.is_empty());
    if strong.is_none() && fast.is_none() {
        return Ok(None);
    }
    let model = |s: Option<&str>| -> Result<String> { s.map(model_id).unwrap_or_else(|| Ok(common.to_string())) };
    Ok(Some(Routing { strong: model(strong)?, fast: model(fast)?, pinned }))
}

/// Routing from the settings: agents chosen by a flag or with `/model` keep their model.
///
/// Routing stays **off** until the owner chooses a model for it, and that is on
/// purpose (D-079, tried and withdrawn 2026-12-03). Using the provider's own small
/// model for easy work was measured twice on a real project: both runs got stuck,
/// 0 of 2 tasks accepted, where the same project on the owner's own model had finished
/// twice. A run that is three times faster and does not finish is worth nothing. The
/// machinery is still here for an owner who picks a fast model themselves with
/// `/model`; it is just not guessed at on their behalf.
pub async fn load_routing(store: &Store, model_spec: &str, a: &RunArgs) -> Result<Option<Routing>> {
    let mut pinned = Vec::new();
    for (role, key) in ROLE_MODEL_KEYS {
        let flag = match role {
            Role::Boss => &a.boss_model,
            Role::Worker => &a.worker_model,
            Role::Security => &a.security_model,
        };
        let saved = store.get_setting(key).await?.is_some_and(|s| !s.trim().is_empty());
        if flag.is_some() || saved {
            pinned.push(role);
        }
    }
    let strong = store.get_setting(STRONG_SETTING).await?;
    let fast = store.get_setting(FAST_SETTING).await?;
    routing_from(strong.as_deref(), fast.as_deref(), &model_id(model_spec)?, pinned)
}

/// Apply per-agent models saved with `/model`, unless a flag already chose that agent's model.
pub async fn apply_saved_role_models(store: &Store, models: &mut RoleModels, a: &RunArgs) -> Result<()> {
    for (role, key) in ROLE_MODEL_KEYS {
        let flag = match role {
            Role::Boss => &a.boss_model,
            Role::Worker => &a.worker_model,
            Role::Security => &a.security_model,
        };
        if flag.is_some() {
            continue;
        }
        if let Some(spec) = store.get_setting(key).await?.filter(|s| !s.trim().is_empty()) {
            set_model(models, role, model_id(&spec)?);
        }
    }
    Ok(())
}

/// Resolve the model and look up the key: everything that can fail before the user types.
/// A missing key or a stopped Docker is not an error here: the live screen opens anyway,
/// says what is missing, and the team checks Docker again when it starts.
pub async fn prepare(store: &Store, a: &RunArgs) -> Result<Prepared> {
    let model_spec = pick_model(a.model.clone(), store.get_setting(MODEL_SETTING).await?);
    let mut models = role_models(&model_spec, a)?;
    if let Some(m) = &a.model {
        store.set_setting(MODEL_SETTING, m).await?;
    }
    apply_saved_role_models(store, &mut models, a).await?;
    let keys = load_keys(store).await?;
    let mut limits = load_limits(store).await.map_err(|e| anyhow!(e))?;
    limits.backup_models = backup_models(store, &keys, &model_spec).await?;
    let routing = load_routing(store, &model_spec, a).await?;
    let coauthor = store
        .get_setting("coauthor")
        .await?
        .unwrap_or_else(|| wardcode_git::DEFAULT_COAUTHOR.to_string());
    Ok(Prepared {
        model_spec,
        models,
        keys,
        limits,
        routing,
        skills_dir: skills_dir()?,
        coauthor,
        cwd: std::env::current_dir()?,
        home: dirs::home_dir(),
    })
}

/// The key of every provider that has one: saved with `/connect` or `wardcode auth login`,
/// or in the provider's environment variable (D-036).
pub async fn load_keys(store: &Store) -> Result<Vec<(String, String)>> {
    let mut keys = Vec::new();
    for p in PROVIDERS {
        if let Some(k) = find_key(store, p.id, std::env::var(p.env).ok()).await? {
            keys.push((p.id.to_string(), k));
        }
    }
    Ok(keys)
}

/// Where to go when a provider's daily limit is reached (D-038): the automatic strong
/// model of every other provider that has a key, in the order of the keys. OpenRouter
/// with a key but no automatic choice (key saved with `auth login`) still backs up with
/// its free router: live check 9 stopped on Groq's daily limit with an OpenRouter key saved.
pub async fn backup_models(store: &Store, keys: &[(String, String)], model_spec: &str) -> Result<Vec<String>> {
    let primary = split_team_model(&model_id(model_spec)?).0.id;
    let mut out = Vec::new();
    for (p, _) in keys.iter().filter(|(p, _)| p != primary) {
        if let Some(saved) = store.get_setting(&auto_model_key(p)).await?
            && let Some(strong) = saved.split_whitespace().next()
        {
            out.push(model_id(strong)?);
        } else if p == OPENROUTER.id {
            out.push(model_id(DEFAULT_MODEL)?);
        }
    }
    Ok(out)
}

/// Folder name used as the project name.
pub fn folder_name(dir: &Path) -> String {
    dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "project".into())
}

pub async fn run(store: &Store, a: RunArgs) -> Result<()> {
    let live = interactive(
        std::io::stdout().is_terminal(),
        std::io::stdin().is_terminal(),
        std::env::var("NO_COLOR").ok(),
    );
    if live {
        return crate::app::run(store, a).await;
    }
    check_docker().await.map_err(|e| anyhow!(e))?;
    let p = prepare(store, &a).await?;
    // Plain mode has no input box for /connect, so it needs the key up front.
    if p.keys.is_empty() {
        bail!("{}", crate::i18n::tr("no API key. Run: wardcode auth login openrouter (or groq)"));
    }
    let st = Style { color: false, width: 80 };
    let mode = if a.maximum { "Maximum" } else { "Standard" };
    let info = BannerInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        models: p.models.clone(),
        dir: p.shown_dir(a.dir.as_deref()),
        mode: mode.into(),
    };
    println!("{}", banner(&info, st, 0));

    let idea = match a.idea.clone() {
        Some(i) => i,
        None => match read_idea()? {
            Some(i) => i,
            None => return Ok(()),
        },
    };
    let dir = p.new_project_dir(a.dir.as_deref(), &idea);
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let team = build_team(
        store,
        SessionOptions {
            name: folder_name(&dir),
            project_dir: dir,
            mode: if a.maximum { Mode::Maximum } else { Mode::Standard },
            models: p.models,
            keys: p.keys,
            limits: p.limits,
            coauthor: p.coauthor,
            resume: None,
            kind: wardcode_core::RunKind::Full,
            routing: p.routing,
            skills_dir: Some(p.skills_dir),
            // This path has no terminal: there is nobody to answer a question.
            unattended: true,
        },
        ev_tx,
    )
    .await
    .map_err(|e| anyhow!(e))?;

    let printer = tokio::spawn(async move {
        while let Some(e) = ev_rx.recv().await {
            let line = format_event(&e, st);
            if !line.is_empty() {
                println!("{line}");
            }
        }
    });
    let (human_tx, human_rx) = mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = watch::channel(false);
    println!("{}", crate::i18n::tr("The team is working. Type a message and press Enter; /stop stops the team."));
    std::thread::spawn(move || read_lines(human_tx, stop_tx));

    let report = team.run(&idea, human_rx, stop_rx).await;
    let _ = printer.await;
    println!("\n{}", report_box(&report, st));
    Ok(())
}

/// Plain mode: ask for the idea on one line. `None` on `/stop` or end of input.
fn read_idea() -> Result<Option<String>> {
    print!("{} ", crate::i18n::tr(IDEA_HINT));
    std::io::stdout().flush()?;
    for line in std::io::stdin().lock().lines() {
        let line = line?.trim().to_string();
        match line.as_str() {
            "" => continue,
            "/stop" | "/exit" => return Ok(None),
            _ => return Ok(Some(line)),
        }
    }
    Ok(None)
}

/// Plain mode: one message per line from stdin.
fn read_lines(human: mpsc::UnboundedSender<String>, stop: watch::Sender<bool>) {
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim().to_string();
        if line == "/stop" {
            let _ = stop.send(true);
            break;
        }
        if !line.is_empty() && human.send(line).is_err() {
            break;
        }
    }
}
