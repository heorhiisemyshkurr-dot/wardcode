//! WardCode core: the three-agent team (D-005), shared chat moderated by the
//! Boss, tools per role (D-020), acceptance rules (D-021) and limits (D-014).

pub mod adapters;
pub mod background;
mod prompts;
pub mod display;
pub mod filediff;
pub mod mcp;
pub mod memory;
pub mod routing;
pub mod rules;
pub mod scan;
pub mod skills;
pub mod turns;
pub mod verify;
pub mod web;
mod team;
mod tools;

use std::sync::Arc;

pub use wardcode_llm::BoxFuture;
use wardcode_sandbox::Sandbox;
pub use team::{apply_edit, earlier_digest, image_data_url, image_paths, mentioned_files, HELPER_STEPS, IMAGE_LIMIT, parse_question, DIGEST_LIMIT, project_title, AGENT_HISTORY, ENTRY_LIMIT, OLD_RESULT_LIMIT, TOOL_RESULT_LIMIT, READ_LIMIT, Team, cut_middle, read_window, request_over_limit, retry_after_secs, shrink_old_results};
pub use tools::tool_names;

/// Starts the project's sandbox once the Boss has chosen the language (P-14).
pub trait SandboxProvider: Send + Sync {
    fn start(&self, language: &str) -> BoxFuture<'_, Result<Arc<dyn Sandbox>, String>>;
}

/// Commits accepted work (P-04). Returns the commit hash, if a commit was made.
pub trait Committer: Send + Sync {
    fn commit(&self, summary: &str) -> BoxFuture<'_, Result<Option<String>, String>>;
    /// Files changed since the last commit, with their old text (D-043). `None` when
    /// this committer cannot tell; then the without-code check is skipped.
    fn changes(&self) -> BoxFuture<'_, Result<Option<Vec<verify::WorkChange>>, String>> {
        Box::pin(async { Ok(None) })
    }
    /// Save every project file before a Worker turn, so `/rewind` can bring it back
    /// (D-047). `None` when this committer cannot.
    fn snapshot(&self, _name: &str) -> BoxFuture<'_, Result<Option<String>, String>> {
        Box::pin(async { Ok(None) })
    }
    /// Put the project back as in snapshot `name` and forget the snapshot.
    fn restore_snapshot(&self, _name: &str) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Err("this committer has no snapshots".to_string()) })
    }
}

/// Provider-side model id for each role (D-005: one model by default, overridable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleModels {
    pub boss: String,
    pub worker: String,
    pub security: String,
}

impl RoleModels {
    pub fn same(model: &str) -> Self {
        Self { boss: model.into(), worker: model.into(), security: model.into() }
    }
}

/// Limits (D-014, D-019) and safety settings. All user-adjustable.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// "Return for rework" verdicts per task (P-11). Default 10.
    pub max_rounds: u32,
    /// Spend limit per run in USD. Default 5.
    pub budget_usd: f64,
    /// Agent turns per run (DL-08 safety net). Default 200.
    pub max_turns: u32,
    /// Model calls inside one agent turn. Default 8.
    pub max_tool_steps: u32,
    /// Turns without tool calls before the idle warning (P-05). Default 3.
    pub idle_turns: u32,
    /// Wait before retrying a per-minute rate limit. Default 60.
    pub rate_limit_wait_secs: u64,
    /// Retries for per-minute rate limits in one request. Default 20: a per-minute
    /// limit always clears, and free tiers hit it all the time (Groq: 8000 tokens a
    /// minute, about 3 requests), so giving up early ends good runs.
    pub rate_limit_retries: u32,
    /// Pauses before each retry after a temporary model error (network, 5xx, a broken
    /// reply); their number is the number of retries. Default 2, 5 and 15 s.
    pub retry_waits_secs: Vec<u64>,
    /// The same, but after the provider took the request and went quiet. Default one
    /// retry after 2 s.
    ///
    /// A timeout is not like the other temporary errors: it has already cost the whole
    /// request timeout. Measured on two real runs, a model that went quiet was retried
    /// three times at full length before the switch, and both runs lost **1222 seconds**
    /// — a fifth of the whole run — to one dead model.
    pub timeout_waits_secs: Vec<u64>,
    /// How long to wait for an answer when retrying after a timeout. Default 90 s.
    ///
    /// The first attempt gets the provider's full timeout (D-070): an honest long
    /// generation must not be cut off. A model that answered nothing in five minutes
    /// does not get another five: it gets 90 seconds to prove it is alive, and then
    /// the run moves to a model that answers.
    pub timeout_retry_secs: u64,
    /// Pauses while the connection is gone (the request never reached the provider).
    /// Not the model's fault: the same model is kept, no fallback. Default about 9
    /// minutes in all: live check 13 lost an hour-long run to a 25-second outage.
    pub network_waits_secs: Vec<u64>,
    /// Model an agent switches to when its own keeps failing (OpenRouter model id).
    /// `None` = stop instead. Default `openrouter/free`, the free-model router.
    pub fallback_model: Option<String>,
    /// Models of other providers (team model strings, in order) to move to when a
    /// provider's daily limit is reached (D-038). Empty = stop at the daily limit.
    pub backup_models: Vec<String>,
    /// Model requests one task may use before the run stops and asks the human (D-045).
    /// Default 100.
    pub max_task_requests: u32,
}

/// The default [`Limits::fallback_model`].
pub const DEFAULT_FALLBACK_MODEL: &str = "openrouter/free";

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_rounds: 10,
            budget_usd: 5.0,
            max_turns: 200,
            max_tool_steps: 8,
            idle_turns: 3,
            rate_limit_wait_secs: 60,
            rate_limit_retries: 20,
            retry_waits_secs: vec![2, 5, 15],
            timeout_waits_secs: vec![2],
            timeout_retry_secs: 90,
            network_waits_secs: vec![5, 10, 20, 30, 60, 60, 60, 60, 60, 60, 60, 60],
            fallback_model: Some(DEFAULT_FALLBACK_MODEL.to_string()),
            backup_models: vec![],
            max_task_requests: 100,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TeamConfig {
    pub models: RoleModels,
    pub limits: Limits,
}

/// What a run of the team should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RunKind {
    /// Plan if needed, then work until every task is accepted (the normal run).
    #[default]
    Full,
    /// Only let the Boss make the plan, then stop so the human can read it (`/plan`).
    PlanOnly,
    /// Security attacks the whole project again and the Boss re-checks it, then
    /// the team fixes whatever was found (`/review`).
    Review,
    /// Only the Boss, talking to the customer: no plan, no Worker, no Security, no
    /// container. It ends when the Boss proposes starting, or when the customer
    /// decides to start without being asked.
    ///
    /// Questions cost nothing here, which is the point: `ask_customer` ends a whole
    /// run, so before this existed every question the Boss had cost one.
    Talk,
}

/// What the UI shows while the team works.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Chat { author: String, text: String },
    Tool { author: String, name: String, detail: String },
    /// A file the Worker wrote, with the changed lines (shown like a code review diff).
    FileChange { author: String, change: filediff::FileChange },
    /// What the run starts with (D-041): the owner's rules, memory notes, skills.
    Context { rules: bool, notes: usize, skills: usize },
    /// An agent takes its turn; `task` is the task the Worker is on.
    TurnStarted { role: String, task: Option<i64> },
    /// A short pause before a retry (a per-minute limit, a provider hiccup). A passing
    /// state for the screen: not a chat line, not in the agents' history.
    Waiting { seconds: u64, reason: String },
    /// Model requests used on a task so far (sent after each turn).
    TaskSpend { id: i64, requests: u64 },
    /// A task was planned or changed status ("pending", "submitted", "accepted").
    TaskUpdate { id: i64, title: String, status: String, hard: bool },
    /// The Boss asks the customer one question with choices (`ask_customer`): the run
    /// stops with [`StopReason::Question`] and the screen offers the options to pick from.
    Ask(Question),
    Notice(String),
    /// Something the team did on its own that needs no action from the human (a nudge
    /// to an agent, an automatic accept). A quiet line, not a warning.
    Note(String),
    /// Sent after every agent turn, for the status line.
    Status(Status),
    Finished(Report),
}

/// A question of the Boss with its choices; `recommended` indexes `options`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub question: String,
    pub options: Vec<AskOption>,
    pub recommended: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskOption {
    pub label: String,
    pub description: String,
}

impl Question {
    /// The question as one chat message: for the history, `/logs` and the plain mode.
    pub fn as_text(&self) -> String {
        let mut s = self.question.clone();
        for (i, o) in self.options.iter().enumerate() {
            let rec = if i == self.recommended { " ★" } else { "" };
            let about = if o.description.is_empty() { String::new() } else { format!(" — {}", o.description) };
            s.push_str(&format!("\n{}. {}{rec}{about}", i + 1, o.label));
        }
        s
    }
}

/// Progress of the run against its limits (D-014).
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    /// Highest rework round among tasks that are not accepted yet.
    pub round: u32,
    pub max_rounds: u32,
    pub cost: f64,
    pub budget: f64,
    pub turn: u32,
    pub max_turns: u32,
    /// Model requests and tokens spent in this run so far.
    pub requests: u64,
    pub tokens: u64,
}

/// Why the run ended.
#[derive(Debug, Clone, PartialEq)]
pub enum StopReason {
    Completed,
    /// [`RunKind::PlanOnly`]: the plan is ready and waits for the human.
    Planned,
    /// The Boss answered the idea with a question instead of a plan: the run ends
    /// without spending more requests and waits for the human's answer.
    Question,
    /// [`RunKind::Talk`]: the Boss thinks nothing important is left to guess and
    /// asks to start the team. `summary` is what it understood, for the customer to
    /// read before agreeing.
    ProposedStart { summary: String },
    RoundsLimit { task_id: i64 },
    /// The team is going round in circles on a task and needs the human (D-045).
    Stuck { task_id: i64, reason: String },
    Budget,
    /// A provider's daily limit is reached and no other provider can take over.
    /// `provider` is its id ("openrouter", "groq").
    DailyLimit { provider: String },
    MaxTurns,
    Stopped,
    Error(String),
}

impl StopReason {
    pub fn id(&self) -> &'static str {
        match self {
            StopReason::Completed => "completed",
            StopReason::Planned => "planned",
            StopReason::Question => "question",
            StopReason::ProposedStart { .. } => "proposed_start",
            StopReason::RoundsLimit { .. } => "rounds_limit",
            StopReason::Stuck { .. } => "stuck",
            StopReason::Budget => "budget",
            StopReason::DailyLimit { .. } => "daily_limit",
            StopReason::MaxTurns => "max_turns",
            StopReason::Stopped => "stopped",
            StopReason::Error(_) => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskSummary {
    pub id: i64,
    pub title: String,
    pub status: String,
    pub rounds: u32,
}

/// Final report for the human (D-014, D-016).
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub project: String,
    pub reason: StopReason,
    pub tasks: Vec<TaskSummary>,
    pub open_findings: Vec<(i64, String)>,
    pub requests: u64,
    pub tokens: u64,
    pub cost: f64,
    /// Where the run's time went.
    pub time: Spent,
}

/// Seconds a run spent on each thing, so a slow run can be explained instead of
/// guessed at.
///
/// Why it exists: a run on a two-file project took 99 minutes, and finding out where
/// that went meant reading message timestamps out of the database by hand. It turned
/// out 1222 s of it was one model that had gone quiet, retried at full length three
/// times over. Nothing in the product showed that, so nobody could have known.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Spent {
    /// Waiting for model answers, failed and abandoned attempts included.
    pub model_secs: u64,
    /// Running tools: commands in the container, file reads and writes, the web.
    pub tool_secs: u64,
    /// Deliberate pauses: rate limits, retries, a lost connection.
    pub wait_secs: u64,
    /// Wall clock from the start of the run.
    pub total_secs: u64,
}

impl Report {
    /// Human-readable report (English, like the rest of the CLI).
    pub fn render(&self) -> String {
        let mut s = String::from("WardCode report\n\n");
        s.push_str(&self.reason_text());
        s.push_str("\n\nTasks:\n");
        if self.tasks.is_empty() {
            s.push_str("  (no plan)\n");
        }
        for t in &self.tasks {
            s.push_str(&format!("  #{} [{}] {} — rounds: {}\n", t.id, t.status, t.title, t.rounds));
        }
        if !self.open_findings.is_empty() {
            s.push_str("\nOpen Security findings:\n");
            for (id, title) in &self.open_findings {
                s.push_str(&format!("  #{id} {title}\n"));
            }
        }
        s.push_str(&format!(
            "\nModel requests: {}, tokens: {}, cost: ${:.4}\n",
            self.requests, self.tokens, self.cost
        ));
        s
    }

    /// Why the run ended, in one or two sentences.
    pub fn reason_text(&self) -> String {
        match &self.reason {
            StopReason::Completed => "All tasks accepted. The project is done.".to_string(),
            StopReason::Planned => {
                "The plan is ready. Read the tasks, then press Enter to start the team \
                 (or type changes for the Boss)."
                    .to_string()
            }
            StopReason::Question => {
                "The Boss has a question (see the chat). Type your answer and the team continues.".to_string()
            }
            StopReason::ProposedStart { summary } => {
                format!("The Boss understood this: {summary}

Start the team, or keep talking.")
            }
            StopReason::Stuck { task_id, reason } => {
                format!("Stopped: the team is stuck on task {task_id} ({reason}).")
            }
            StopReason::RoundsLimit { task_id } => {
                format!("Stopped: task {task_id} reached the rounds limit (D-014).")
            }
            StopReason::Budget => "Stopped: the API budget is used up (D-014).".to_string(),
            StopReason::DailyLimit { provider } => match provider.as_str() {
                "openrouter" => "Stopped: the OpenRouter daily request limit is reached. Top up OpenRouter with $10 \
                    to get 1000 free requests per day (D-016), or connect Groq as a backup (/connect)."
                    .to_string(),
                "groq" => "Stopped: the Groq daily limit for this model is reached (Groq counts requests and tokens \
                    per day). Try again later, or connect OpenRouter as a backup (/connect)."
                    .to_string(),
                other => format!("Stopped: the {other} daily limit is reached. Try again later or connect another provider."),
            },
            StopReason::MaxTurns => "Stopped: the turn limit for this run is reached.".to_string(),
            StopReason::Stopped => "Stopped by the user.".to_string(),
            StopReason::Error(e) => format!("Stopped because of an error: {e}"),
        }
    }
}
