//! The live WardCode screen: animated banner, the input box (the main element),
//! slash commands, pickers, the team chat and a structured status bar.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use wardcode_core::adapters::{
    SessionOptions, build_team, check_docker, folder_session, run_project_tests, session_path, undo_last_commit,
};
use wardcode_core::skills::{
    PROJECT_SKILLS_DIR, discard, fetch, install as install_skill, load_manifest, parse_source, remove as remove_skill,
    set_enabled as set_skill_enabled,
};
use wardcode_core::{Event, Question, RunKind, Status, StopReason};
use wardcode_llm::catalog::live_models;
use wardcode_llm::providers::{GROQ, NVIDIA, OPENROUTER, PROVIDERS, Provider, detect as detect_provider, spec_of, split_team_model};
use wardcode_llm::catalog::{Catalog, MODELS_DEV_URL};
use wardcode_sandbox::{ExecResult, Mode, Role};
use wardcode_store::{SessionInfo, Store};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tokio::sync::{mpsc, watch};

use crate::commands::{self, Command};
use crate::i18n::{LANGUAGE_SETTING, Lang, lang, set_lang, tr, tr_dyn, trf};
use crate::live::{Live, agent_details, live_panel};
use crate::input::{Action, Editor};
use crate::run::{
    DEFAULT_MODEL, FAST_SETTING, IDEA_HINT, MODEL_SETTING, STRONG_SETTING, apply_saved_role_models, auto_model_key, backup_models, load_routing, Prepared, ROLE_MODEL_KEYS, RunArgs, folder_name, model_of, model_id,
    pick_model, prepare, role_models, set_model,
};
use crate::screen::Screen;
use crate::view::{
    AgentState, Bar, BannerInfo, DEFAULT_HELP, Focus, InputView, Mood, StatusView, Style, agents_text, ago,
    author_name, banner, budget_text, command_echo, short_models, command_hints, cursor_on, error_block, format_event, help_text, info_line,
    input_panel, logs_text, memory_text, menu, rules_text, skills_preview, skills_text, diff_text, DIFF_LINES, model_item, ok_line, report_box, Menu, MenuItem, status_bar, status_text, test_text, warn_line,
};

/// Animation frame time.
const TICK: Duration = Duration::from_millis(80);
const NO_DOCKER: &str = "Docker is not running: start Docker Desktop";
const NO_KEY: &str = "No API key yet: type /connect (OpenRouter or Groq, both have free models)";
/// Sent to a running team by `/review`.
const REVIEW_MESSAGE: &str = "Please do a full review now. Security: attack the whole project again and \
report every problem. Boss: re-check the accepted work and create fix tasks for open findings.";
/// Help line under the box while a session can be continued.
const SESSION_HELP: &str = "enter send · /new new session · / commands";
/// Default number of entries for `/logs`.
const LOG_LINES: usize = 20;

/// What the input box shows while a key is typed: one dot per character, never the key.
pub fn masked(secret: &str) -> String {
    "•".repeat(secret.chars().count())
}

/// What `/model` sets: every agent, one agent, or a routing model (D-032).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    All,
    Agent(Role),
    Strong,
    Fast,
}

enum Choice {
    /// First step of `/model`: all agents (`None`) or one.
    Target(Vec<Target>),
    Model { target: Target, specs: Vec<String> },
    Session(Vec<SessionInfo>),
    /// Which provider to connect (`None` = later).
    Provider(Vec<Option<&'static Provider>>),
    /// Install downloaded skills: for all projects, this project, or cancel.
    InstallSkills(wardcode_core::skills::Fetched),
    /// The interface language.
    Language,
    /// An answer to the Boss's question: the options' labels; the last item is "type my own".
    Answer(Vec<String>),
    /// The Boss asked to start the team after a talk: start, or keep talking.
    StartTeam,
}

struct Picker {
    title: String,
    /// What is chosen now, shown under the title.
    context: Option<(&'static str, String)>,
    items: Vec<MenuItem>,
    choice: Choice,
    selected: usize,
}

struct Running {
    human: mpsc::UnboundedSender<String>,
    stop: watch::Sender<bool>,
    events: mpsc::UnboundedReceiver<Event>,
}

/// Results of command work that runs in the background so the screen stays live.
enum JobDone {
    /// Models chosen automatically for a provider after its key was added (D-037).
    AutoModels { provider: &'static Provider, result: Result<Option<(String, String)>, String> },
    Test(Result<(String, ExecResult), String>),
    /// `/skills add`: the downloaded repository, waiting for the owner's decision.
    Skills(Result<wardcode_core::skills::Fetched, String>),
    /// `/push` or `/pr` finished: what was done, or why not (D-067).
    Publish(Result<String, String>),
    /// The clipboard's picture, saved as a file (D-064).
    Clipboard { result: Result<String, String>, asked: bool },
}

/// How the last run ended, for the mascot and the agent dots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Success,
    Failure,
}

struct App<'a> {
    store: &'a Store,
    args: RunArgs,
    prep: Prepared,
    st: Style,
    screen: Screen,
    editor: Editor,
    picker: Option<Picker>,
    running: Option<Running>,
    /// A message typed while the team was stopping: it starts the next run.
    queued: Option<String>,
    /// The project's files for `@` completion: the folder, when they were listed, the list.
    mention_files: Option<(PathBuf, std::time::Instant, Vec<String>)>,
    /// A picture is being read from the clipboard.
    reading_clipboard: bool,
    status: Option<Status>,
    /// Session that a message continues; `None` means the next message starts a new one.
    session: Option<SessionInfo>,
    /// Enter alone continues `session` (offered at start-up and after `/plan`).
    offered: bool,
    /// The last run was `/plan`: Enter starts the team on that plan.
    planned: bool,
    /// The Boss's last `ask_customer`: offered as a menu once the run stops for it.
    pending_ask: Option<Question>,
    info: BannerInfo,
    tick: u32,
    /// `/connect` is waiting for the user to paste an API key.
    asking_key: bool,
    /// Live Crew panel (D-041) and when the current run started.
    live: Live,
    live_start: std::time::Instant,
    /// The provider whose key page was opened, for the hint in the box.
    asking_for: Option<&'static Provider>,
    /// Docker did not answer at start-up; cleared once a team starts.
    docker_down: bool,
    /// Project id of the running or last team.
    project: Option<String>,
    /// The agent that has the turn.
    speaker: Option<Role>,
    outcome: Option<Outcome>,
    /// What a background command is doing, e.g. "running tests".
    job: Option<&'static str>,
    jobs_tx: mpsc::UnboundedSender<JobDone>,
    jobs_rx: mpsc::UnboundedReceiver<JobDone>,
}

/// Run the live screen until `/exit` or Ctrl+C with nothing running.
pub async fn run(store: &Store, args: RunArgs) -> Result<()> {
    let width = crossterm::terminal::size().map(|(w, _)| w).unwrap_or(80);
    let st = Style { color: true, width };
    // Everything that can fail is checked before the screen takes the terminal.
    let prep = match prepare(store, &args).await {
        Ok(p) => p,
        Err(e) => {
            // Still show who we are, then the reason.
            let saved = store.get_setting(MODEL_SETTING).await.ok().flatten();
            if let Ok(models) = role_models(&pick_model(args.model.clone(), saved), &args) {
                let dir = match &args.dir {
                    Some(d) => d.display().to_string(),
                    None => std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default(),
                };
                let info = BannerInfo {
                    version: env!("CARGO_PKG_VERSION").into(),
                    models,
                    dir,
                    mode: mode_name(args.maximum).into(),
                };
                println!("{}", banner(&info, Style { color: true, width }, crate::view::LOGO_SHOWN));
            }
            return Err(e);
        }
    };
    let info = BannerInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        models: prep.models.clone(),
        dir: prep.shown_dir(args.dir.as_deref()),
        mode: mode_name(args.maximum).into(),
    };
    let session = if args.idea.is_none() && args.dir.is_none() {
        store.sessions(Some(&session_path(&prep.cwd))).await?.into_iter().next()
    } else {
        None
    };
    let (jobs_tx, jobs_rx) = mpsc::unbounded_channel();
    let mut app = App {
        store,
        offered: session.is_some(),
        planned: false,
        pending_ask: None,
        session,
        args,
        prep,
        st,
        screen: Screen::start()?,
        editor: Editor::default(),
        picker: None,
        running: None,
        queued: None,
        mention_files: None,
        reading_clipboard: false,
        status: None,
        info,
        tick: 0,
        asking_key: false,
        asking_for: None,
        live: Live::default(),
        live_start: std::time::Instant::now(),
        docker_down: false,
        project: None,
        speaker: None,
        outcome: None,
        job: None,
        jobs_tx,
        jobs_rx,
    };
    app.screen.banner(&banner(&app.info, st, 0));
    // Docker is checked again when the team starts; here it is only a hint.
    app.docker_down = !matches!(tokio::time::timeout(Duration::from_secs(5), check_docker()).await, Ok(Ok(())));
    // First run (no key yet): offer a free provider right away (D-039).
    if app.prep.keys.is_empty() && app.args.idea.is_none() {
        app.open_provider_picker(true);
    }
    app.redraw();
    if let Some(idea) = app.args.idea.clone() {
        // An idea given on the command line opens the same talk a typed one does.
        let kind = app.next_kind();
        app.start(idea, kind).await;
    }
    app.event_loop().await;
    app.screen.finish();
    Ok(())
}

fn mode_name(maximum: bool) -> &'static str {
    if maximum { "Maximum" } else { "Standard" }
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// The next team event, or never when no team runs.
async fn next_event(r: &mut Option<Running>) -> Option<Event> {
    match r {
        Some(r) => r.events.recv().await,
        None => std::future::pending().await,
    }
}

impl App<'_> {
    async fn event_loop(&mut self) {
        let (key_tx, mut keys) = mpsc::unbounded_channel();
        std::thread::spawn(move || crate::input::read_inputs(key_tx));
        let mut ticker = tokio::time::interval(TICK);
        loop {
            tokio::select! {
                Some(input) = keys.recv() => match input {
                    crate::input::Input::Key(k) => {
                        if !self.on_key(k).await {
                            break;
                        }
                    }
                    crate::input::Input::Paste(text) => {
                        // Into the message box only; menus take keys.
                        if self.picker.is_none() {
                            // A picture file dragged into the window arrives as its path; a
                            // terminal's Ctrl+V with only a picture in the clipboard pastes
                            // nothing, so an empty paste looks for a picture.
                            match crate::images::image_path_in(&text).filter(|_| !self.asking_key) {
                                Some(path) => self.editor.attach_image(&path),
                                None if text.trim().is_empty() && !self.asking_key => self.paste_picture(false),
                                None => self.editor.paste(&text),
                            }
                            self.redraw();
                        }
                    }
                },
                Some(e) = next_event(&mut self.running) => self.on_event(e).await,
                Some(j) = self.jobs_rx.recv() => self.on_job(j).await,
                _ = ticker.tick() => self.on_tick(),
            }
        }
    }

    fn width(&self) -> u16 {
        crossterm::terminal::size().map(|(w, _)| w).unwrap_or(self.st.width).saturating_sub(1).max(20)
    }

    fn style(&self) -> Style {
        Style { color: true, width: self.width() }
    }

    // ---------- state ----------

    fn agent_states(&self) -> [AgentState; 3] {
        if self.running.is_some() {
            return Role::ALL.map(|r| if Some(r) == self.speaker { AgentState::Working } else { AgentState::Waiting });
        }
        match self.outcome {
            Some(Outcome::Success) => [AgentState::Done; 3],
            Some(Outcome::Failure) => [AgentState::Error; 3],
            None => [AgentState::Idle; 3],
        }
    }

    fn mood(&self) -> Mood {
        if self.running.is_some() || self.job.is_some() {
            return Mood::Work;
        }
        match self.outcome {
            Some(Outcome::Success) => Mood::Success,
            Some(Outcome::Failure) => Mood::Error,
            None => Mood::Idle,
        }
    }

    fn mood_label(&self) -> String {
        if let Some(job) = self.job {
            return format!("{}…", tr_dyn(job));
        }
        if self.running.is_some() {
            let ms = self.live_start.elapsed().as_millis() as u64;
            if let Some((until, _)) = &self.live.waiting
                && *until > ms
            {
                return trf("waiting {n} s…", &[("n", &(until - ms).div_ceil(1000).to_string())]);
            }
            let who = self.speaker.map(|r| author_name(r.id())).unwrap_or("WardCode");
            return trf("{who} is working…", &[("who", who)]);
        }
        match self.outcome {
            Some(Outcome::Success) => "done".into(),
            Some(Outcome::Failure) => "stopped".into(),
            None => "ready".into(),
        }
    }

    fn model_label(&self) -> String {
        if let Some(r) = &self.prep.routing {
            return short_models(&r.strong, Some(&r.fast));
        }
        let m = &self.prep.models;
        if m.boss == m.worker && m.worker == m.security {
            // Short: "openrouter/free", "gpt-oss-120b · Groq"; full ids are in /agents.
            short_models(&m.boss, None)
        } else {
            "per agent · /agents".into()
        }
    }

    fn busy(&mut self) -> bool {
        if self.running.is_some() {
            self.info("The team is working. Stop it first with /stop.");
            return true;
        }
        if let Some(job) = self.job {
            self.info(&trf("Wait a moment: {job}.", &[("job", &tr_dyn(job))]));
            return true;
        }
        false
    }

    /// The project the session commands (`/status`, `/logs`, …) talk about.
    fn project_id(&self) -> Option<String> {
        self.project.clone().or_else(|| self.session.as_ref().map(|s| s.id.clone()))
    }

    async fn session_of(&self, id: &str) -> Option<SessionInfo> {
        self.store.sessions(None).await.ok()?.into_iter().find(|s| s.id == id)
    }

    /// The current session, or a note that there is none yet.
    async fn current_session(&mut self) -> Option<SessionInfo> {
        let found = match self.project_id() {
            Some(id) => self.session_of(&id).await,
            None => None,
        };
        if found.is_none() {
            self.info("No session yet: type an idea, or /plan <idea> to see the plan first.");
        }
        found
    }

    /// The current session, or the folder itself when the team has not worked here yet.
    /// `true` means a saved session. Commands that need no model use this, so they
    /// also work without an API key.
    async fn session_or_folder(&self) -> (SessionInfo, bool) {
        if let Some(id) = self.project_id()
            && let Some(s) = self.session_of(&id).await
        {
            return (s, true);
        }
        (folder_session(&self.prep.cwd, self.args.maximum, now()), false)
    }

    // ---------- drawing ----------

    fn redraw(&mut self) {
        let lines = self.bottom();
        self.screen.set_bottom(lines);
    }

    fn bottom(&self) -> Vec<String> {
        let w = self.width();
        if let Some(p) = &self.picker {
            let m = Menu { title: &p.title, context: p.context.clone(), items: &p.items, selected: p.selected };
            return menu(&m, w, true).lines().map(String::from).collect();
        }
        let mut lines: Vec<String> = Vec::new();
        // The live panel while the team works; folded on short windows (Tab unfolds it).
        if self.running.is_some() && self.live.running {
            let rows = crossterm::terminal::size().map(|(_, h)| h).unwrap_or(40);
            let mut live = self.live.clone();
            live.collapsed = live.collapsed || rows < 30;
            let ms = self.live_start.elapsed().as_millis() as u64;
            lines.extend(live_panel(&live, ms, w, self.tick, true));
        }
        // What is still missing, right above the box; each line goes away once fixed.
        if self.running.is_none() {
            for (missing, text) in [(self.prep.keys.is_empty(), NO_KEY), (self.docker_down, NO_DOCKER)] {
                if missing {
                    lines.extend(warn_line(text, w, true).lines().map(String::from));
                }
            }
        }
        let shown_key = masked(&self.editor.buffer);
        let continue_hint;
        let key_hint = match self.asking_for {
            Some(p) => trf("paste your {provider} key ({prefix}…)", &[("provider", p.name), ("prefix", p.key_prefix)]),
            None => "paste an OpenRouter or Groq key".to_string(),
        };
        let (title, hint, help, buffer) = if self.asking_key {
            ("api key", key_hint.as_str(), "enter save · esc cancel", shown_key.as_str())
        } else if self.running.is_some() {
            ("message the team", "write to the team", "enter send · esc interrupt · alt+v picture · /status progress", self.editor.buffer.as_str())
        } else {
            // Short hints that fit the box; "/new" goes to the help line under it.
            let (hint, help) = match &self.session {
                Some(_) if self.planned && self.offered => ("Enter: start the team, or type changes", SESSION_HELP),
                Some(s) if self.offered => {
                    continue_hint = trf("Enter: continue \"{idea}\"", &[("idea", &cut(s.label(), 30))]);
                    (continue_hint.as_str(), SESSION_HELP)
                }
                Some(_) => ("answer or message the team", SESSION_HELP),
                None => (IDEA_HINT, DEFAULT_HELP),
            };
            ("message", hint, help, self.editor.buffer.as_str())
        };
        let focus = if !buffer.is_empty() {
            Focus::Typing
        } else if self.running.is_some() {
            Focus::Busy
        } else {
            Focus::Ready
        };
        // The masked key has one dot per character, so the cursor stands at the same place.
        let at = Some(self.editor.cursor_chars());
        let view = InputView { buffer, hint, title, help, cursor: Some(cursor_on(self.tick)), at, focus };
        lines.extend(input_panel(&view, w, true).lines().map(String::from));
        if !self.asking_key {
            let files = self.mention_files.as_ref().map(|(_, _, f)| f.as_slice()).unwrap_or_default();
            match crate::mentions::matching_files(files, self.editor.current_word()) {
                Some(found) => lines.extend(crate::view::file_hints(&found, w, true)),
                None => lines.extend(command_hints(&self.editor.buffer, w, true)),
            }
        }
        let label = self.mood_label();
        let model = self.model_label();
        let bar = Bar {
            mood: self.mood(),
            tick: self.tick,
            label: &label,
            model: &model,
            mode: mode_name(self.args.maximum),
            agents: self.agent_states(),
            key: !self.prep.keys.is_empty(),
            docker: !self.docker_down,
            status: if self.running.is_some() { self.status.as_ref() } else { None },
        };
        lines.extend(status_bar(&bar, w, true));
        lines
    }

    fn print(&mut self, text: &str) {
        self.screen.print(text);
    }

    fn info(&mut self, text: &str) {
        let line = info_line(text, self.width(), true);
        self.print(&line);
    }

    fn ok(&mut self, text: &str) {
        let line = ok_line(text, self.width(), true);
        self.print(&line);
    }

    fn error(&mut self, code: &str, title: &str, why: Option<&str>, fix: Option<&str>) {
        let block = error_block(code, title, why, fix, self.width(), true);
        self.print(&block);
    }

    /// One animation frame. The banner animates as long as it is in the window, also
    /// above later output (the owner wants it alive the whole time); the bottom block
    /// (face, status, cursor, agent dots) animates always: it is built every frame and
    /// drawn whenever it changed, so no frame of an animation is lost.
    fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        if self.screen.banner_visible() {
            // The banner frame also rewrites the bottom block, so give it the current one.
            self.screen.stage_bottom(self.bottom());
            let text = banner(&self.info, self.st, self.tick);
            self.screen.redraw_banner(&text);
            return;
        }
        let lines = self.bottom();
        if lines != self.screen.bottom_lines() {
            self.screen.set_bottom(lines);
        }
    }

    // ---------- team ----------

    async fn on_event(&mut self, e: Event) {
        let ms = self.live_start.elapsed().as_millis() as u64;
        self.live.on_event(&e, ms);
        match e {
            Event::Status(s) => {
                self.status = Some(s);
                self.redraw();
            }
            Event::Ask(q) => {
                self.pending_ask = Some(q);
            }
            Event::Finished(r) => {
                self.running = None;
                self.speaker = None;
                let outcome = match r.reason {
                    StopReason::Completed | StopReason::Planned => Some(Outcome::Success),
                    StopReason::Stopped | StopReason::Question => None,
                    _ => Some(Outcome::Failure),
                };
                self.finished(r, outcome).await;
                if let Some(text) = self.queued.take() {
                    self.start(text, RunKind::Full).await;
                }
            }
            other => {
                if let Event::Chat { author, .. } | Event::Tool { author, .. } | Event::FileChange { author, .. } = &other
                    && let Some(role) = Role::parse(author)
                {
                    self.speaker = Some(role);
                }
                // A pause is shown by the live panel and the status bar, not as a chat line.
                if matches!(other, Event::Waiting { .. }) {
                    self.redraw();
                    return;
                }
                let text = format_event(&other, self.style());
                self.print(&text);
            }
        }
    }

    async fn finished(&mut self, r: wardcode_core::Report, outcome: Option<Outcome>) {
        self.outcome = outcome;
        self.status = None;
        let text = report_box(&r, self.style());
        self.print(&text);
        self.planned = r.reason == StopReason::Planned;
        self.offered = self.planned;
        self.session = self.session_of(&r.project).await;
        match self.pending_ask.take() {
            Some(q) if r.reason == StopReason::Question => self.open_answer_picker(q),
            _ => {}
        }
        if let StopReason::ProposedStart { summary } = &r.reason {
            self.open_start_picker(summary.clone());
        }
        self.redraw();
    }

    /// The Boss's question as a menu, like a question dialog: the recommended option
    /// first and marked, then the others, and "type my own answer" last.
    fn open_answer_picker(&mut self, q: Question) {
        let (items, labels) = crate::view::answer_menu(&q);
        self.picker = Some(Picker {
            title: "question from the Boss".into(),
            context: Some(("◆", q.question)),
            items,
            choice: Choice::Answer(labels),
            selected: 0,
        });
    }

    /// Read the clipboard's picture in the background: the screen stays live meanwhile
    /// (reading it took seconds and froze the window). `asked`: the owner pressed the
    /// picture key, so an empty clipboard is worth saying.
    fn paste_picture(&mut self, asked: bool) {
        if self.reading_clipboard {
            return;
        }
        let Some(dir) = crate::images::images_dir() else { return };
        self.reading_clipboard = true;
        let tx = self.jobs_tx.clone();
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(JobDone::Clipboard { result: crate::images::save_clipboard_image(&dir), asked });
        });
    }

    async fn on_job(&mut self, j: JobDone) {
        // A picture from the clipboard is not one of the jobs the status shows.
        if let JobDone::Clipboard { result, asked } = j {
            self.reading_clipboard = false;
            match result {
                Ok(path) => self.editor.attach_image(&path),
                Err(e) if asked => self.error("E-IMG", "the picture was not added", Some(&e), Some("copy a picture (Win+Shift+S), then press Ctrl+V or Alt+V")),
                Err(_) => {}
            }
            self.redraw();
            return;
        }
        self.job = None;
        match j {
            JobDone::Test(Ok((command, result))) => {
                let text = test_text(&command, &result, self.style());
                self.print(&text);
            }
            JobDone::Test(Err(e)) => self.error("E-TEST", "cannot run the tests", Some(&e), None),
            // Handled above.
            JobDone::Clipboard { .. } => {}
            JobDone::Publish(Ok(done)) => self.ok(&done),
            JobDone::Publish(Err(e)) => self.error("E-GIT", "nothing was sent to GitHub", Some(&e), None),
            JobDone::Skills(Ok(f)) => {
                let text = skills_preview(&f, self.style());
                self.print(&text);
                let n = f.skills.len();
                let what = if n == 1 { tr("it").to_string() } else { trf("all {n}", &[("n", &n.to_string())]) };
                let items = vec![
                    MenuItem { title: trf("Install {what} for all projects", &[("what", &what)]), detail: self.prep.skills_dir.display().to_string(), tags: vec![] },
                    MenuItem { title: trf("Install {what} for this project only", &[("what", &what)]), detail: PROJECT_SKILLS_DIR.into(), tags: vec![] },
                    MenuItem { title: "Cancel".into(), detail: "nothing is installed".into(), tags: vec![] },
                ];
                self.picker = Some(Picker {
                    title: "install skills?".into(),
                    context: Some(("from", format!("{} @ {}", f.source.label, &f.commit[..7.min(f.commit.len())]))),
                    items,
                    choice: Choice::InstallSkills(f),
                    selected: 0,
                });
            }
            JobDone::AutoModels { provider, result } => self.apply_auto_models(provider, result).await,
            JobDone::Skills(Err(e)) => self.error("E-SKILL", "no skills were downloaded", Some(&e), Some("check the name: /skills add owner/repo or owner/repo/path")),
        }
        self.redraw();
    }

    /// Choose free tool models for `provider` in the background (D-037).
    fn choose_models_for(&mut self, provider: &'static Provider, key: String) {
        self.job = Some("choosing models");
        let tx = self.jobs_tx.clone();
        tokio::spawn(async move {
            let result = async {
                let catalog = Catalog::fetch(MODELS_DEV_URL).await.and_then(|t| Catalog::from_json(&t)).map_err(|e| e.to_string())?;
                // The provider's own list, so a model it no longer serves is not chosen.
                let live = if provider.id == "openrouter" {
                    None
                } else {
                    Some(live_models(provider.base_url, &key).await.map_err(|e| e.to_string())?)
                };
                Ok(catalog.auto_models(provider.id, live.as_deref()))
            }
            .await;
            let _ = tx.send(JobDone::AutoModels { provider, result });
        });
    }

    /// Keep the automatic choice for a provider, and use it now when the current
    /// model belongs to a provider without a key (nothing would work otherwise).
    async fn apply_auto_models(&mut self, provider: &'static Provider, result: Result<Option<(String, String)>, String>) {
        let (strong, fast) = match result {
            Ok(Some(pair)) => pair,
            Ok(None) => return self.error("E-MODEL", &trf("no {provider} model with tools was found", &[("provider", provider.name)]), None, Some("pick one with /model")),
            Err(e) => return self.error("E-MODEL", "models were not chosen automatically", Some(&e), Some("pick one with /model")),
        };
        if let Err(e) = self.save_auto_models(provider, &strong, &fast).await {
            self.error("E-MODEL", "the chosen models were not saved", Some(&e), Some("pick one with /model"));
        }
    }

    async fn save_auto_models(&mut self, provider: &'static Provider, strong: &str, fast: &str) -> Result<(), String> {
        let e = |e: wardcode_store::StoreError| e.to_string();
        self.store.set_setting(&auto_model_key(provider.id), &format!("{strong} {fast}")).await.map_err(e)?;
        let current_works = model_id(&self.prep.model_spec)
            .map(|m| self.prep.keys.iter().any(|(p, _)| p == split_team_model(&m).0.id))
            .unwrap_or(false);
        if current_works {
            self.prep.limits.backup_models =
                backup_models(self.store, &self.prep.keys, &self.prep.model_spec).await.map_err(|e| e.to_string())?;
            self.ok(&trf(
                "{provider} is ready as a backup: when today's requests run out, the team moves to {model}. /model switches now.",
                &[("provider", provider.name), ("model", strong)],
            ));
            return Ok(());
        }
        let routed = strong != fast;
        self.store.set_setting(MODEL_SETTING, strong).await.map_err(e)?;
        self.store.set_setting(STRONG_SETTING, if routed { strong } else { "" }).await.map_err(e)?;
        self.store.set_setting(FAST_SETTING, if routed { fast } else { "" }).await.map_err(e)?;
        self.prep.model_spec = strong.to_string();
        self.prep.models = role_models(strong, &self.args).map_err(|e| e.to_string())?;
        apply_saved_role_models(self.store, &mut self.prep.models, &self.args).await.map_err(|e| e.to_string())?;
        self.prep.routing = load_routing(self.store, strong, &self.args).await.map_err(|e| e.to_string())?;
        self.prep.limits.backup_models =
            backup_models(self.store, &self.prep.keys, strong).await.map_err(|e| e.to_string())?;
        self.info.models = self.prep.models.clone();
        self.ok(&if routed {
            trf(
                "Models chosen for {provider}: {strong} for the Boss, Security and hard tasks, {fast} for easy tasks. /model changes them.",
                &[("provider", provider.name), ("strong", strong), ("fast", fast)],
            )
        } else {
            trf("Model chosen for {provider}: {model}. /model changes it.", &[("provider", provider.name), ("model", strong)])
        });
        self.ok("Now type what the team should build.");
        Ok(())
    }

    /// Start the team: continue the current session, or create a new one for `message`.
    async fn start(&mut self, message: String, kind: RunKind) {
        if self.prep.keys.is_empty() {
            self.error("E-KEY", "no API key yet", Some("the agents need an OpenRouter key to think"), Some("type /connect and paste your key (free at openrouter.ai/keys)"));
            return;
        }
        let (dir, resume, mode) = match &self.session {
            Some(s) => (
                PathBuf::from(&s.path),
                Some(s.id.clone()),
                if s.mode == "maximum" { Mode::Maximum } else { Mode::Standard },
            ),
            None => {
                if message.is_empty() {
                    return;
                }
                let mode = if self.args.maximum { Mode::Maximum } else { Mode::Standard };
                (self.prep.new_project_dir(self.args.dir.as_deref(), &message), None, mode)
            }
        };
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let built = build_team(
            self.store,
            SessionOptions {
                name: folder_name(&dir),
                project_dir: dir,
                mode,
                models: self.prep.models.clone(),
                keys: self.prep.keys.clone(),
                limits: self.prep.limits.clone(),
                coauthor: self.prep.coauthor.clone(),
                resume,
                kind,
                routing: self.prep.routing.clone(),
                skills_dir: Some(self.prep.skills_dir.clone()),
                // The owner is right here, so the Boss may ask.
                unattended: false,
            },
            ev_tx,
        )
        .await;
        let team = match built {
            Ok(t) => t,
            Err(e) => {
                self.error("E-START", "cannot start the team", Some(&e), Some("make sure Docker Desktop is running, then try again"));
                return;
            }
        };
        self.project = Some(team.project().to_string());
        let (human_tx, human_rx) = mpsc::unbounded_channel();
        let (stop_tx, stop_rx) = watch::channel(false);
        tokio::spawn(async move {
            team.run(&message, human_rx, stop_rx).await;
        });
        self.running = Some(Running { human: human_tx, stop: stop_tx, events: ev_rx });
        self.live.start();
        self.live_start = std::time::Instant::now();
        self.docker_down = false;
        self.offered = false;
        self.planned = false;
        self.outcome = None;
        self.speaker = None;
        self.status = None;
        self.redraw();
    }

    /// Stop the team now (D-063): the agent's model request or wait is cut short. The
    /// session stays: the next message continues it.
    fn stop_team(&mut self) {
        if let Some(r) = &self.running {
            if *r.stop.borrow() {
                return;
            }
            let _ = r.stop.send(true);
            self.info("Stopped. Type what to change and press Enter: the team goes on with it.");
        }
    }

    /// Forget the current session so the next message starts a new one.
    fn forget_session(&mut self) {
        self.session = None;
        self.project = None;
        self.offered = false;
        self.planned = false;
        self.outcome = None;
    }

    // ---------- keys ----------

    /// Returns `false` when WardCode should quit.
    async fn on_key(&mut self, k: KeyEvent) -> bool {
        if k.kind != KeyEventKind::Press {
            return true;
        }
        let handled = self.on_key_inner(k).await;
        // "@" typed: list the project's files for completion (again after a few seconds,
        // as the team adds files).
        if self.editor.current_word().starts_with('@') {
            self.refresh_mention_files();
            self.redraw();
        }
        handled
    }

    /// The project folder `@` completes from: the session's, else the folder WardCode
    /// was started for.
    fn mention_root(&self) -> PathBuf {
        match &self.session {
            Some(s) => PathBuf::from(&s.path),
            None => self.args.dir.clone().or_else(|| std::env::current_dir().ok()).unwrap_or_default(),
        }
    }

    fn refresh_mention_files(&mut self) {
        let root = self.mention_root();
        let fresh = self.mention_files.as_ref().is_some_and(|(r, at, _)| *r == root && at.elapsed().as_secs() < 5);
        if !fresh {
            let files = crate::mentions::project_files(&root);
            self.mention_files = Some((root, std::time::Instant::now(), files));
        }
    }

    async fn on_key_inner(&mut self, k: KeyEvent) -> bool {
        let ctrl_c = k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL);
        if self.picker.is_some() {
            self.on_picker_key(k.code, ctrl_c).await;
            self.redraw();
            return true;
        }
        if self.asking_key {
            self.on_key_input(k, ctrl_c).await;
            self.redraw();
            return true;
        }
        // Esc interrupts the team at once, like Ctrl+C, without quitting.
        if k.code == KeyCode::Esc && self.running.is_some() {
            self.stop_team();
            self.redraw();
            return true;
        }
        // Ctrl+V or Alt+V, in any keyboard layout: the picture in the clipboard (D-064).
        if crate::images::is_picture_key(&k) {
            // Ctrl+V may also mean text (the terminal pastes that itself): no error then.
            self.paste_picture(k.modifiers.contains(KeyModifiers::ALT));
            return true;
        }
        if k.code == KeyCode::Tab {
            let files = self.mention_files.as_ref().map(|(_, _, f)| f.as_slice()).unwrap_or_default();
            let file = crate::mentions::matching_files(files, self.editor.current_word()).and_then(|f| f.first().map(|s| s.to_string()));
            if let Some(file) = file {
                self.editor.replace_current_word(&format!("@{file} "));
            } else if self.editor.buffer.is_empty() {
                // Tab on an empty box folds or unfolds the live panel.
                self.live.collapsed = !self.live.collapsed;
            } else if let Some(done) = commands::complete(&self.editor.buffer) {
                self.editor.set(&done);
            }
            self.redraw();
            return true;
        }
        if k.code == KeyCode::Enter && self.editor.buffer.trim().is_empty() && self.running.is_none() && self.offered {
            self.start(String::new(), RunKind::Full).await;
            return true;
        }
        match self.editor.handle(k) {
            Action::None => {}
            Action::Stop => {
                if self.running.is_none() {
                    return false;
                }
                self.stop_team();
            }
            Action::Send(text) => match commands::parse(&text) {
                Some(Ok((cmd, arg))) => {
                    let echo = command_echo(text.trim(), self.width(), true);
                    self.print(&echo);
                    if !self.command(cmd, arg).await {
                        return false;
                    }
                }
                Some(Err(e)) => {
                    let echo = command_echo(text.trim(), self.width(), true);
                    self.print(&echo);
                    self.error("E-CMD", &e, None, Some("type /help to see every command"));
                }
                None => match &self.running {
                    // A team that is stopping reads no more: the message starts the next
                    // run as soon as this one has ended.
                    Some(r) if *r.stop.borrow() => {
                        self.queued = Some(text);
                        self.info("Your message goes to the team as soon as it has stopped.");
                    }
                    Some(r) => {
                        let _ = r.human.send(text);
                    }
                    None => {
                        let kind = self.next_kind();
                        self.start(text, kind).await;
                    }
                },
            },
        }
        self.redraw();
        true
    }

    /// Keys while `/connect` waits for the key. Esc or Ctrl+C cancels; Enter saves.
    async fn on_key_input(&mut self, k: KeyEvent, ctrl_c: bool) {
        if ctrl_c || k.code == KeyCode::Esc {
            self.editor.clear();
            self.asking_key = false;
            self.info("Cancelled: no key was saved.");
            return;
        }
        // No earlier messages in the key box.
        if matches!(k.code, KeyCode::Up | KeyCode::Down) {
            return;
        }
        let Action::Send(key) = self.editor.handle(k) else { return };
        self.editor.forget(&key);
        // The key itself says whose it is (D-036).
        let Some(provider) = detect_provider(&key) else {
            let known: Vec<String> =
                PROVIDERS.iter().map(|p| trf("{provider} keys start with {prefix}", &[("provider", p.name), ("prefix", p.key_prefix)])).collect();
            return self.error("E-KEY", "this is not a key WardCode knows", Some(&known.join("; ")), Some("paste it again, or press Esc"));
        };
        let mut out = Vec::new();
        match crate::auth::login(self.store, provider.id, "default", &key, &mut out).await {
            Ok(()) => {
                self.prep.keys.retain(|(p, _)| p != provider.id);
                self.prep.keys.push((provider.id.to_string(), key.trim().to_string()));
                self.asking_key = false;
                let msg = String::from_utf8_lossy(&out).trim().to_string();
                self.ok(&msg);
                self.choose_models_for(provider, key.trim().to_string());
            }
            // Stay in key mode so the user can paste again or press Esc.
            Err(e) => self.error("E-KEY", "the key was not saved", Some(&e.to_string()), Some("paste it again, or press Esc")),
        }
    }

    async fn on_picker_key(&mut self, code: KeyCode, ctrl_c: bool) {
        let Some(p) = &mut self.picker else { return };
        match code {
            _ if ctrl_c => self.cancel_picker(),
            KeyCode::Esc => self.cancel_picker(),
            KeyCode::Up => p.selected = p.selected.saturating_sub(1),
            KeyCode::Down => p.selected = (p.selected + 1).min(p.items.len().saturating_sub(1)),
            KeyCode::Enter => {
                if let Some(p) = self.picker.take() {
                    self.choose(p).await;
                }
            }
            _ => {}
        }
    }

    /// Close the picker without choosing; a download waiting to be installed is deleted.
    fn cancel_picker(&mut self) {
        if let Some(Picker { choice: Choice::InstallSkills(f), .. }) = self.picker.take() {
            discard(&f);
            self.info("Cancelled: no skills were installed.");
        }
    }

    /// "Connect a free model provider": at the first start and with `/connect` (D-039).
    fn open_provider_picker(&mut self, first_run: bool) {
        let has = |id: &str| self.prep.keys.iter().any(|(p, _)| p == id);
        let mut items = Vec::new();
        let mut choices = Vec::new();
        for (p, about) in [
            (&GROQ, "free, no card · its own daily limit for every model (about 1 000 requests)"),
            (&OPENROUTER, "free models · 50 requests a day, 1 000 after a $10 top-up"),
            (&NVIDIA, "free key, no card · about 40 requests a minute, for prototyping"),
        ] {
            items.push(MenuItem {
                title: p.name.into(),
                detail: format!("{about} · {}", p.keys_url),
                tags: if has(p.id) { vec!["connected"] } else { vec![] },
            });
            choices.push(Some(p));
        }
        items.push(MenuItem {
            title: if first_run { "Later".into() } else { "Cancel".into() },
            detail: "/connect any time".into(),
            tags: vec![],
        });
        choices.push(None);
        let title = if first_run { "welcome · connect a free model provider" } else { "connect a provider" };
        self.picker = Some(Picker {
            title: title.into(),
            context: Some(("tip", "connect both: when one runs out for the day, the team moves to the other".into())),
            items,
            choice: Choice::Provider(choices),
            selected: 0,
        });
    }

    /// `/language` without an argument: a menu of the four languages, the current one marked.
    fn open_language_picker(&mut self) {
        let now = lang();
        let items = Lang::ALL
            .iter()
            .map(|l| MenuItem { title: l.name().into(), detail: l.code().into(), tags: if *l == now { vec!["current"] } else { vec![] } })
            .collect();
        self.picker = Some(Picker {
            title: "interface language".into(),
            context: None,
            items,
            choice: Choice::Language,
            selected: Lang::ALL.iter().position(|l| *l == now).unwrap_or(0),
        });
    }

    /// Switch the interface language now and keep it for the next start.
    async fn set_language(&mut self, l: Lang) {
        set_lang(l);
        match self.store.set_setting(LANGUAGE_SETTING, l.code()).await {
            Ok(()) => self.ok(&trf("Interface language: {name}. The agents keep writing in the language of your idea.", &[("name", l.name())])),
            Err(e) => self.error("E-DB", "the language was not saved", Some(&e.to_string()), None),
        }
    }

    /// Open the provider's key page and wait for the key.
    fn ask_key(&mut self, p: &'static Provider) {
        self.editor.clear();
        self.asking_key = true;
        self.asking_for = Some(p);
        match crate::browser::open(p.keys_url) {
            Ok(()) => self.info(&trf(
                "Opened {url} in your browser: sign in, create a key, copy it, then paste it here.",
                &[("url", p.keys_url)],
            )),
            Err(_) => self.info(&trf("Open {url} to create a free key, then paste it here.", &[("url", p.keys_url)])),
        }
        self.info("The key is shown as dots and saved like `wardcode auth login`. Esc cancels.");
    }

    /// What a message starts when nothing is running.
    ///
    /// Before there is a plan the owner is still working out what they want, and
    /// that is a talk with the Boss alone: no container, no Worker, and a question
    /// costs a message instead of a whole run. Once tasks exist the team is real and
    /// a message goes to it as before.
    fn next_kind(&self) -> RunKind {
        match &self.session {
            Some(s) if s.tasks_total > 0 => RunKind::Full,
            _ => RunKind::Talk,
        }
    }

    /// The Boss believes it understands and asks to begin. The owner decides.
    fn open_start_picker(&mut self, summary: String) {
        let items = vec![
            MenuItem {
                title: tr("Start the team").into(),
                detail: tr("The Boss plans, the Worker builds, Security checks.").into(),
                tags: vec!["recommended"],
            },
            MenuItem {
                title: tr("Keep talking").into(),
                detail: tr("Nothing is built yet; say what is still wrong or missing.").into(),
                tags: vec![],
            },
        ];
        self.picker = Some(Picker {
            title: "start the team?".into(),
            context: Some(("◆", summary)),
            items,
            choice: Choice::StartTeam,
            selected: 0,
        });
    }

    async fn choose(&mut self, p: Picker) {
        match p.choice {
            Choice::StartTeam => {
                if p.selected == 0 {
                    self.start(String::new(), RunKind::Full).await;
                } else {
                    self.info("Still talking. Say what is wrong or missing, and the Boss will ask again when it is ready.");
                }
            }
            Choice::Answer(labels) => match labels.get(p.selected) {
                // The choice goes to the Boss as the customer's answer.
                Some(label) => self.start(label.clone(), RunKind::Full).await,
                None => self.info("Type your answer and press Enter."),
            },
            Choice::Language => {
                if let Some(lang) = Lang::ALL.get(p.selected).copied() {
                    self.set_language(lang).await;
                }
            }
            Choice::Provider(list) => match list.get(p.selected).copied().flatten() {
                Some(provider) => self.ask_key(provider),
                None => self.info("You can connect a provider any time with /connect."),
            },
            Choice::InstallSkills(f) => {
                let target = match p.selected {
                    0 => Some(self.prep.skills_dir.clone()),
                    1 => Some(std::path::Path::new(&self.session_or_folder().await.0.path).join(PROJECT_SKILLS_DIR)),
                    _ => None,
                };
                match target {
                    None => self.info("Cancelled: no skills were installed."),
                    Some(root) => {
                        let mut done = vec![];
                        for k in &f.skills {
                            match install_skill(&root, k, &f.source.label, &f.commit) {
                                Ok(()) => done.push(k.name.clone()),
                                Err(e) => self.error("E-SKILL", &trf("{name} was not installed", &[("name", &k.name)]), Some(&e), None),
                            }
                        }
                        if !done.is_empty() {
                            self.ok(&trf(
                                "Installed {names} in {dir}. The agents get them from the next run.",
                                &[("names", &done.join(", ")), ("dir", &root.display().to_string())],
                            ));
                        }
                    }
                }
                discard(&f);
            }
            Choice::Target(targets) => {
                if let Some(t) = targets.get(p.selected).copied() {
                    self.open_model_picker(t).await;
                }
            }
            Choice::Model { target, specs } => {
                let Some(spec) = specs.get(p.selected).cloned() else { return };
                if let Err(e) = self.save_model(target, &spec).await {
                    self.error("E-MODEL", "the model was not changed", Some(&e), None);
                }
            }
            Choice::Session(list) => {
                let Some(s) = list.get(p.selected).cloned() else { return };
                self.info(&trf("Continuing \"{idea}\" in {dir}", &[("idea", &cut(s.label(), 50)), ("dir", &s.path)]));
                self.project = Some(s.id.clone());
                self.session = Some(s);
                if self.prep.keys.is_empty() {
                    // Without a key the session is only opened: /status, /logs, /budget,
                    // /test and /undo work on it; Enter continues once a key is added.
                    self.offered = true;
                    self.info("Opened. /status, /logs, /budget, /test and /undo work now; /connect a key to continue the team.");
                    return;
                }
                self.offered = false;
                self.start(String::new(), RunKind::Full).await;
            }
        }
    }

    /// Save a model for every agent, for one, or for routing, and use it from now on.
    async fn save_model(&mut self, target: Target, spec: &str) -> Result<(), String> {
        let model = model_id(spec).map_err(|e| e.to_string())?;
        let e = |e: wardcode_store::StoreError| e.to_string();
        match target {
            Target::All => {
                // "All agents" means one model for everyone: per-agent models and routing are cleared.
                self.store.set_setting(MODEL_SETTING, spec).await.map_err(e)?;
                for key in ROLE_MODEL_KEYS.iter().map(|(_, k)| *k).chain([STRONG_SETTING, FAST_SETTING]) {
                    self.store.set_setting(key, "").await.map_err(e)?;
                }
                self.prep.model_spec = spec.to_string();
                self.prep.models = role_models(spec, &self.args).map_err(|e| e.to_string())?;
                self.ok(&trf("All agents now use {model} (saved for next time).", &[("model", spec)]));
            }
            Target::Agent(r) => {
                let key = ROLE_MODEL_KEYS.iter().find(|(role, _)| *role == r).map(|(_, k)| *k).unwrap_or_default();
                self.store.set_setting(key, spec).await.map_err(e)?;
                set_model(&mut self.prep.models, r, model);
                self.ok(&trf(
                    "{agent} now uses {model} (saved for next time); routing leaves this agent alone.",
                    &[("agent", author_name(r.id())), ("model", spec)],
                ));
            }
            Target::Strong | Target::Fast => {
                let (key, what) = if target == Target::Strong {
                    (STRONG_SETTING, "Strong model (Boss, Security, hard tasks)")
                } else {
                    (FAST_SETTING, "Fast model (easy tasks)")
                };
                self.store.set_setting(key, spec).await.map_err(e)?;
                self.ok(&trf("{what}: {model} (saved for next time).", &[("what", tr(what)), ("model", spec)]));
            }
        }
        self.prep.routing =
            load_routing(self.store, &self.prep.model_spec, &self.args).await.map_err(|e| e.to_string())?;
        self.prep.limits.backup_models =
            backup_models(self.store, &self.prep.keys, &self.prep.model_spec).await.map_err(|e| e.to_string())?;
        self.info.models = self.prep.models.clone();
        Ok(())
    }

    // ---------- commands ----------

    /// Returns `false` for `/exit`.
    async fn command(&mut self, cmd: Command, arg: String) -> bool {
        match cmd {
            Command::Help => {
                let text = help_text(self.style());
                self.print(&text);
            }
            Command::Plan => {
                if arg.is_empty() {
                    self.error("E-ARG", "/plan needs an idea", None, Some("type /plan and what to build, e.g. /plan a CLI calculator in Python"));
                } else if !self.busy() {
                    self.forget_session();
                    self.start(arg, RunKind::PlanOnly).await;
                }
            }
            Command::Status => self.show_status().await,
            Command::Agent => match Role::parse(arg.trim().to_lowercase().as_str()) {
                Some(role) => {
                    let model = spec_of(model_of(&self.prep.models, role));
                    let text = agent_details(&self.live, role, &model, self.width(), true);
                    self.print(&text);
                }
                None => self.error("E-ARG", "/agent needs an agent", None, Some("/agent boss, /agent worker or /agent security")),
            },
            Command::Agents => {
                let text = agents_text(&self.prep.models, self.agent_states(), self.style());
                self.print(&text);
            }
            Command::Review => self.review().await,
            Command::Test => self.test().await,
            Command::Undo => self.undo().await,
            Command::Push => self.push(&arg).await,
            Command::Pr => self.pull_request().await,
            Command::Logs => self.logs(&arg).await,
            Command::Budget => self.budget().await,
            Command::Rules => self.rules().await,
            Command::Memory => self.memory(&arg).await,
            Command::Skills => self.skills(&arg).await,
            Command::Diff => self.diff(&arg).await,
            Command::Rewind => self.rewind().await,
            Command::Stop => {
                if self.running.is_some() {
                    self.stop_team();
                } else {
                    self.info("Nothing is running.");
                }
            }
            Command::Exit => {
                self.stop_team();
                return false;
            }
            Command::New => {
                if !self.busy() {
                    self.forget_session();
                    self.info("New session. What should the team build?");
                }
            }
            Command::Clear => {
                if !self.busy() {
                    self.forget_session();
                    self.screen.clear();
                    self.tick = 0;
                    self.screen.banner(&banner(&self.info, self.st, 0));
                }
            }
            Command::Model => {
                if !self.busy() {
                    self.open_role_picker();
                }
            }
            Command::Language => {
                if arg.is_empty() {
                    self.open_language_picker();
                } else {
                    match Lang::parse(&arg) {
                        Some(lang) => self.set_language(lang).await,
                        None => self.error("E-ARG", &trf("unknown language {lang}", &[("lang", &arg)]), None, Some("/language en, uk, ru or de")),
                    }
                }
            }
            Command::Connect => {
                if !self.busy() {
                    self.open_provider_picker(false);
                }
            }
            Command::Resume => {
                if !self.busy() {
                    self.open_session_picker().await;
                }
            }
        }
        true
    }

    async fn show_status(&mut self) {
        let (s, saved) = self.session_or_folder().await;
        let tasks = self.store.tasks(&s.id).await.unwrap_or_default();
        let findings = self.store.findings(&s.id).await.unwrap_or_default();
        let view = StatusView {
            name: &s.name,
            path: &s.path,
            running: self.running.is_some(),
            models: &self.prep.models,
            agents: self.agent_states(),
            status: if self.running.is_some() { self.status.as_ref() } else { None },
            tasks: &tasks,
            findings: &findings,
            tick: self.tick,
        };
        let text = status_text(&view, self.style());
        self.print(&text);
        if !saved {
            self.info("No team session in this folder yet: type an idea, or /plan <idea>.");
        }
    }

    async fn review(&mut self) {
        if let Some(r) = &self.running {
            let _ = r.human.send(REVIEW_MESSAGE.to_string());
            self.ok("Asked the team for a full review.");
            return;
        }
        if self.job.is_some() {
            self.busy();
            return;
        }
        if self.prep.keys.is_empty() {
            self.error("E-KEY", "/review needs an API key", Some("the Security agent and the Boss are models: they need a key to think"), Some("type /connect and paste your key (free at openrouter.ai/keys)"));
            return;
        }
        let Some(s) = self.current_session().await else { return };
        self.project = Some(s.id.clone());
        self.session = Some(s);
        self.start(String::new(), RunKind::Review).await;
    }

    async fn test(&mut self) {
        if self.busy() {
            return;
        }
        let (s, _) = self.session_or_folder().await;
        self.job = Some("running tests");
        self.info("Running the project's tests in the Worker container…");
        let (store, tx) = (self.store.clone(), self.jobs_tx.clone());
        tokio::spawn(async move {
            let _ = tx.send(JobDone::Test(run_project_tests(&store, &s).await));
        });
    }

    /// `/push` (D-067): only the owner sends the project out.
    async fn push(&mut self, arg: &str) {
        if self.busy() {
            return;
        }
        let target = match crate::publish::push_target(arg) {
            Ok(t) => t,
            Err(e) => return self.error("E-ARG", "/push takes new or a repository address", Some(&e), Some("e.g. /push new")),
        };
        let (s, _) = self.session_or_folder().await;
        let dir = PathBuf::from(&s.path);
        let name = folder_name(&dir);
        self.job = Some("sending to GitHub");
        self.info("Sending the project to GitHub…");
        let (coauthor, tx) = (self.prep.coauthor.clone(), self.jobs_tx.clone());
        tokio::spawn(async move {
            let _ = tx.send(JobDone::Publish(crate::publish::push(&dir, &coauthor, target, &name).await));
        });
    }

    /// `/pr` (D-067): a pull request with what the team did.
    async fn pull_request(&mut self) {
        if self.busy() {
            return;
        }
        let (s, _) = self.session_or_folder().await;
        let dir = PathBuf::from(&s.path);
        let title = s.label().to_string();
        let accepted: Vec<(i64, String)> = self
            .store
            .tasks(&s.id)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t.status == "accepted")
            .map(|t| (t.id, t.title))
            .collect();
        self.job = Some("opening a pull request");
        self.info("Sending the work to a new branch and opening a pull request…");
        let (coauthor, tx) = (self.prep.coauthor.clone(), self.jobs_tx.clone());
        tokio::spawn(async move {
            let r = crate::publish::pull_request(&dir, &coauthor, &title, &accepted).await.map(|url| crate::i18n::trf("Pull request opened: {url}", &[("url", &url)]));
            let _ = tx.send(JobDone::Publish(r));
        });
    }

    async fn undo(&mut self) {
        if self.busy() {
            return;
        }
        let (s, _) = self.session_or_folder().await;
        match undo_last_commit(self.store, &s, &self.prep.coauthor).await {
            Ok(line) => self.ok(&line),
            Err(e) => self.error("E-UNDO", "nothing was undone", Some(&e), None),
        }
    }

    async fn logs(&mut self, arg: &str) {
        let n = if arg.is_empty() {
            LOG_LINES
        } else {
            match arg.parse::<usize>() {
                Ok(n) if n > 0 => n,
                _ => return self.error("E-ARG", "/logs takes a number", None, Some("e.g. /logs 50")),
            }
        };
        let (s, _) = self.session_or_folder().await;
        let messages = self.store.messages(&s.id).await.unwrap_or_default();
        let text = logs_text(&messages, n, self.style());
        self.print(&text);
    }

    async fn budget(&mut self) {
        let (s, saved) = self.session_or_folder().await;
        let runs = if saved { self.store.runs(&s.id).await } else { self.store.all_runs().await };
        let runs = runs.unwrap_or_default();
        let live = if self.running.is_some() { self.status.as_ref() } else { None };
        let text = budget_text(&runs, live, self.prep.limits.budget_usd, now(), self.style());
        self.print(&text);
        if !saved {
            self.info("No team session in this folder yet: these are the totals of all projects.");
        }
    }

    /// `/rewind` (D-047): the project files as they were before the Worker's last turn.
    async fn rewind(&mut self) {
        if self.busy() {
            return;
        }
        let (s, _) = self.session_or_folder().await;
        let dir = std::path::Path::new(&s.path);
        if !dir.join(".git").exists() {
            self.info("Nothing to rewind: the team has not worked in this folder yet.");
            return;
        }
        let repo = wardcode_git::GitRepo::new(dir, &self.prep.coauthor);
        let last = match repo.snapshots().await {
            Ok(list) => list.last().cloned(),
            Err(e) => return self.error("E-GIT", "cannot read the snapshots", Some(&e.to_string()), None),
        };
        let Some((name, hash)) = last else {
            self.info("No snapshot yet: one is saved before every Worker turn.");
            return;
        };
        match repo.restore_snapshot(&name).await {
            Ok(()) => {
                let left = repo.snapshots().await.map(|l| l.len()).unwrap_or(0);
                let line = trf(
                    "The project is back as it was before the Worker's turn ({hash}). /diff shows what is left of the change; \
                     /rewind again goes one more turn back ({snapshots} left).",
                    &[("hash", &hash), ("snapshots", &crate::view::plural(left as u32, "snapshot", "snapshots"))],
                );
                self.ok(&line);
            }
            Err(e) => self.error("E-GIT", "the project was not rewound", Some(&e.to_string()), None),
        }
    }

    async fn diff(&mut self, arg: &str) {
        let task = if arg.is_empty() {
            None
        } else {
            match arg.trim_start_matches('#').parse::<i64>() {
                Ok(n) if n > 0 => Some(n),
                _ => return self.error("E-ARG", "/diff takes a task number", None, Some("e.g. /diff 3, or /diff for everything")),
            }
        };
        let (s, _) = self.session_or_folder().await;
        let dir = std::path::Path::new(&s.path);
        if !dir.join(".git").exists() {
            self.info("No Git repository here yet: the team creates one when it starts working.");
            return;
        }
        let repo = wardcode_git::GitRepo::new(dir, &self.prep.coauthor);
        let result = match task {
            None => repo.diff_since_wardcode().await.map(|d| Some(("diff · what WardCode changed".to_string(), d))),
            Some(n) => repo.diff_task(n).await.map(|d| d.map(|d| (trf("diff · task #{n}", &[("n", &n.to_string())]), d))),
        };
        match result {
            Ok(Some((title, d))) => {
                let text = diff_text(&title, &d, DIFF_LINES, self.style());
                self.print(&text);
            }
            Ok(None) => self.info(&trf(
                "Task #{id} has no commit yet: a task is committed when the Boss accepts it.",
                &[("id", &task.unwrap_or_default().to_string())],
            )),
            Err(e) => self.error("E-GIT", "cannot read the changes", Some(&e.to_string()), None),
        }
    }

    async fn skills(&mut self, arg: &str) {
        let project_root = std::path::Path::new(&self.session_or_folder().await.0.path).join(PROJECT_SKILLS_DIR);
        let global_root = self.prep.skills_dir.clone();
        let words: Vec<&str> = arg.split_whitespace().collect();
        match words.as_slice() {
            [] => {
                let text = skills_text(&load_manifest(&global_root), &load_manifest(&project_root), self.style());
                self.print(&text);
                let trusted = self.trusted_skill_repos().await;
                self.info(&trf("The Boss installs skills himself only from: {list}.", &[("list", &trusted.join(", "))]));
            }
            [verb @ ("trust" | "untrust"), spec] => {
                if parse_source(spec).is_err() {
                    return self.error("E-ARG", "not a GitHub repository", None, Some("e.g. /skills trust anthropics/skills"));
                }
                let repo = wardcode_core::skills::repo_of(spec);
                let saved = self.store.get_setting(wardcode_core::skills::TRUSTED_SETTING).await.ok().flatten().unwrap_or_default();
                let mut own: Vec<String> = saved.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
                let default = wardcode_core::skills::DEFAULT_TRUSTED.iter().any(|d| d.eq_ignore_ascii_case(&repo));
                let msg = if *verb == "trust" {
                    if !default && !own.iter().any(|o| o.eq_ignore_ascii_case(&repo)) {
                        own.push(repo.clone());
                    }
                    "{repo} is trusted: the Boss installs its skills without asking."
                } else if default {
                    return self.info(&trf("{repo} is trusted by default and stays trusted.", &[("repo", &repo)]));
                } else {
                    own.retain(|o| !o.eq_ignore_ascii_case(&repo));
                    "{repo} is not trusted any more."
                };
                match self.store.set_setting(wardcode_core::skills::TRUSTED_SETTING, &own.join("
")).await {
                    Ok(()) => self.ok(&trf(msg, &[("repo", &repo)])),
                    Err(e) => self.error("E-SKILL", "the setting was not saved", Some(&e.to_string()), None),
                }
            }
            ["add", spec] => {
                if self.busy() {
                    return;
                }
                let source = match parse_source(spec) {
                    Ok(s) => s,
                    Err(e) => return self.error("E-ARG", "not a GitHub repository", Some(&e), Some("e.g. /skills add anthropics/skills")),
                };
                self.job = Some("downloading skills");
                self.info(&trf("Downloading {source}…", &[("source", &source.label)]));
                let tx = self.jobs_tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(JobDone::Skills(fetch(&source, &global_root).await));
                });
            }
            [verb @ ("remove" | "on" | "off"), name] => {
                if self.running.is_some() {
                    self.info("The team is working: skills can be changed after /stop.");
                    return;
                }
                // The project copy first: it is the one the agents use.
                let mut changed = Ok(false);
                for root in [&project_root, &global_root] {
                    changed = match *verb {
                        "remove" => remove_skill(root, name),
                        v => set_skill_enabled(root, name, v == "on"),
                    };
                    if !matches!(changed, Ok(false)) {
                        break;
                    }
                }
                match changed {
                    Ok(true) => self.ok(&trf(
                        "Skill {name}: {state}.",
                        &[("name", name), ("state", tr(match *verb { "remove" => "removed", "on" => "on", _ => "off" }))],
                    )),
                    Ok(false) => self.error("E-ARG", &trf("no skill {name}", &[("name", name)]), None, Some("type /skills to see the installed ones")),
                    Err(e) => self.error("E-SKILL", "the skill was not changed", Some(&e), None),
                }
            }
            _ => self.error("E-ARG", "unknown /skills option", None, Some("/skills, /skills add owner/repo, /skills off|on|remove <name>, /skills trust|untrust owner/repo")),
        }
    }

    /// Repositories the Boss installs skills from without asking (D-057).
    async fn trusted_skill_repos(&self) -> Vec<String> {
        let saved = self.store.get_setting(wardcode_core::skills::TRUSTED_SETTING).await.ok().flatten();
        wardcode_core::skills::trusted_repos(saved.as_deref())
    }

    async fn memory(&mut self, arg: &str) {
        let (s, saved) = self.session_or_folder().await;
        let words: Vec<&str> = arg.split_whitespace().collect();
        match words.as_slice() {
            [] => {
                let notes = self.store.notes(&s.id).await.unwrap_or_default();
                let text = memory_text(&notes, self.style());
                self.print(&text);
                if !saved {
                    self.info("No team session in this folder yet, so there is nothing to remember.");
                }
            }
            ["forget", n] => {
                let Ok(id) = n.trim_start_matches('#').parse::<i64>() else {
                    return self.error("E-ARG", "/memory forget takes a note number", None, Some("e.g. /memory forget 3"));
                };
                if self.running.is_some() {
                    self.info("The team is working: notes can be changed after /stop.");
                    return;
                }
                match self.store.delete_note(&s.id, id).await {
                    Ok(true) => self.ok(&trf("Note #{id} is forgotten: the agents will not get it any more.", &[("id", &id.to_string())])),
                    Ok(false) => {
                        self.error("E-ARG", &trf("there is no note #{id} in this project", &[("id", &id.to_string())]), None, Some("type /memory to see the notes"))
                    }
                    Err(e) => self.error("E-DB", "the note was not deleted", Some(&e.to_string()), None),
                }
            }
            _ => self.error("E-ARG", "unknown /memory option", None, Some("/memory, or /memory forget <n>")),
        }
    }

    async fn rules(&mut self) {
        let (s, _) = self.session_or_folder().await;
        let dir = std::path::Path::new(&s.path);
        let file = dir.join(wardcode_core::rules::RULES_FILE).display().to_string();
        match wardcode_core::rules::read_rules(dir) {
            Ok(r) => {
                let text = rules_text(&file, r.as_ref(), self.style());
                self.print(&text);
            }
            Err(e) => self.error("E-RULES", "cannot read the rules", Some(&e), Some("check that WARDCODE.md is a normal text file")),
        }
    }

    fn open_role_picker(&mut self) {
        let mut items = vec![MenuItem { title: "All agents".into(), detail: self.prep.model_spec.clone(), tags: vec![] }];
        let mut targets = vec![Target::All];
        for r in Role::ALL {
            let detail = spec_of(model_of(&self.prep.models, r));
            items.push(MenuItem { title: author_name(r.id()).into(), detail, tags: vec![] });
            targets.push(Target::Agent(r));
        }
        let routed = |m: Option<&String>| match m {
            Some(m) => spec_of(m),
            None => tr("not set: routing is off").into(),
        };
        let r = self.prep.routing.as_ref();
        items.push(MenuItem {
            title: "Routing: strong model".into(),
            detail: format!("{} · {}", tr("Boss, Security, hard tasks"), routed(r.map(|r| &r.strong))),
            tags: vec![],
        });
        targets.push(Target::Strong);
        items.push(MenuItem {
            title: "Routing: fast model".into(),
            detail: format!("{} · {}", tr("easy tasks"), routed(r.map(|r| &r.fast))),
            tags: vec![],
        });
        targets.push(Target::Fast);
        self.picker = Some(Picker {
            title: "model · who".into(),
            context: Some(("now", self.model_label())),
            items,
            choice: Choice::Target(targets),
            selected: 0,
        });
    }

    async fn open_model_picker(&mut self, target: Target) {
        let catalog = match Catalog::fetch(MODELS_DEV_URL).await.and_then(|t| Catalog::from_json(&t)) {
            Ok(c) => c,
            Err(e) => {
                self.error("E-NET", "cannot load the model list", Some(&e.to_string()), Some("check the internet connection"));
                return;
            }
        };
        let mut models = Vec::new();
        for (provider, _) in &self.prep.keys {
            let list = if provider == "openrouter" {
                catalog.models(provider, true)
            } else {
                catalog.models(provider, false).into_iter().filter(|m| m.status.is_none()).collect()
            };
            models.extend(list.into_iter().map(|m| (provider.clone(), m)));
        }
        if self.prep.keys.is_empty() {
            models.extend(catalog.models("openrouter", true).into_iter().map(|m| ("openrouter".to_string(), m)));
        }
        if models.is_empty() {
            self.info("No models with tool support were found for your providers.");
            return;
        }
        let r = self.prep.routing.as_ref();
        let current = match target {
            Target::All => self.prep.model_spec.clone(),
            Target::Agent(role) => spec_of(model_of(&self.prep.models, role)),
            Target::Strong => r.map(|r| spec_of(&r.strong)).unwrap_or_else(|| self.prep.model_spec.clone()),
            Target::Fast => r.map(|r| spec_of(&r.fast)).unwrap_or_else(|| self.prep.model_spec.clone()),
        };
        let specs: Vec<String> = models.iter().map(|(p, m)| format!("{p}/{}", m.id)).collect();
        let items = models
            .iter()
            .zip(&specs)
            .map(|((_, m), spec)| {
                let context = m.limit.as_ref().map(|l| l.context);
                model_item(spec.strip_prefix("openrouter/").unwrap_or(spec), &m.name, context, *spec == current, spec == DEFAULT_MODEL)
            })
            .collect();
        let selected = specs.iter().position(|s| *s == current).unwrap_or(0);
        let who = match target {
            Target::All => "all agents",
            Target::Agent(role) => author_name(role.id()),
            Target::Strong => "strong (routing)",
            Target::Fast => "fast (routing)",
        };
        self.picker = Some(Picker {
            title: trf("model · {who} · free, with tools", &[("who", &tr_dyn(who))]),
            context: Some(("current", current.strip_prefix("openrouter/").unwrap_or(&current).to_string())),
            items,
            choice: Choice::Model { target, specs },
            selected,
        });
    }

    async fn open_session_picker(&mut self) {
        let list = match self.store.sessions(None).await {
            Ok(l) => l,
            Err(e) => {
                self.error("E-DB", "cannot read sessions", Some(&e.to_string()), None);
                return;
            }
        };
        if list.is_empty() {
            self.info("No saved sessions yet.");
            return;
        }
        let now = now();
        let items = list
            .iter()
            .map(|s| MenuItem {
                title: s.label().to_string(),
                detail: format!("{} · {}/{} tasks · {}", ago(now - s.created_at), s.tasks_done, s.tasks_total, s.path),
                tags: vec![],
            })
            .collect();
        self.picker = Some(Picker {
            title: "resume a session".into(),
            context: None,
            items,
            choice: Choice::Session(list),
            selected: 0,
        });
    }
}
