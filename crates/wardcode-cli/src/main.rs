//! WardCode command-line interface.

use anyhow::Result;
use clap::{Parser, Subcommand};
use wardcode_cli::{auth, keys, mcp, run};
use wardcode_cli::i18n::{LANGUAGE_SETTING, Lang, set_lang, trf};
use wardcode_core::adapters::{LIMIT_KEYS, load_limits, save_limit};
use wardcode_llm::catalog::{Catalog, MODELS_DEV_URL};

use wardcode_llm::{ChatMessage, ChatRequest, LlmClient};
use wardcode_store::{Store, default_db_path};

#[derive(Parser)]
#[command(
    name = "wardcode",
    version,
    about = "WardCode — a team of AI agents that builds software",
    after_help = "Run `wardcode` with no command to open the team screen in the current folder."
)]
struct Cli {
    /// Without a command, WardCode asks what to build and starts the team.
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Manage provider credentials (stored like OpenCode, D-008).
    Auth {
        #[command(subcommand)]
        action: AuthAction,
    },
    /// List OpenRouter models that support tools (from models.dev).
    Models {
        /// Show paid models too (default: free only).
        #[arg(long)]
        all: bool,
    },
    /// Send one question to a model and print the answer.
    Ask {
        /// Model in provider/model format, e.g. openrouter/<id>:free
        #[arg(long)]
        model: String,
        question: String,
    },
    /// Start the Boss, Worker and Security team on an idea.
    Run {
        /// What to build.
        idea: String,
        /// Project folder (created if missing).
        #[arg(long)]
        dir: std::path::PathBuf,
        /// Model for all agents, e.g. openrouter/<id>:free (see `wardcode models`).
        /// Default: the last one used, else openrouter/openrouter/free.
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        boss_model: Option<String>,
        #[arg(long)]
        worker_model: Option<String>,
        #[arg(long)]
        security_model: Option<String>,
        /// Maximum permission mode (root, shared network) instead of Standard (D-007).
        #[arg(long)]
        maximum: bool,
    },
    /// Show or change limits: max_rounds, budget_usd, max_turns.
    Settings {
        #[command(subcommand)]
        action: SettingsAction,
    },
    /// External MCP servers and which agents may use them.
    Mcp {
        #[command(subcommand)]
        action: McpAction,
    },
}

#[derive(Subcommand)]
enum McpAction {
    /// Add a server: `wardcode mcp add github -- gh-mcp --stdio`.
    Add {
        /// Short name; it appears in every tool name, so no `__` in it.
        name: String,
        /// Environment variable the server reads its key from.
        #[arg(long)]
        secret_env: Option<String>,
        /// Ask for the key now; it is read without echo and stored masked.
        #[arg(long)]
        secret: bool,
        /// The program to run, and its arguments, after `--`.
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Show the servers, who may use them, and whether a key is stored.
    List,
    /// Let roles use a server: `wardcode mcp grant github boss,worker` (or `all`).
    Grant { name: String, roles: String },
    /// Take a server away from roles; the rest keep it.
    Revoke { name: String, roles: String },
    /// Allow or forbid tools that change things outside: `on` or `off`.
    /// Security only ever reads, whatever this says.
    Write { name: String, allowed: String },
    /// Turn a server on or off without forgetting how it was set up.
    Enable { name: String },
    Disable { name: String },
    /// Start a server, print the tools it offers, stop. Saves nothing.
    Test { name: String },
    /// Forget a server, and its key with it.
    Remove { name: String },
    /// What the agents actually called outside, in the newest project.
    Log,
    /// Serve WardCode itself over MCP, so Claude Code or Cursor can read what the
    /// team has done. Speaks stdio: the outside client starts this as a child
    /// process. Reading only, unless --allow-spending is given.
    Serve {
        /// Also offer wardcode_ask, which spends the owner's money on a model.
        #[arg(long)]
        allow_spending: bool,
    },
}

#[derive(Subcommand)]
enum SettingsAction {
    /// Show the current limits.
    List,
    /// Change a limit, e.g. `wardcode settings set max_rounds 5`.
    Set { key: String, value: String },
}

#[derive(Subcommand)]
enum AuthAction {
    /// Save an API key. The key is read without echo.
    Login {
        #[arg(default_value = "openrouter")]
        provider: String,
        #[arg(long, default_value = "default")]
        label: String,
    },
    /// List saved keys (masked).
    List,
    /// Remove a saved key.
    Logout {
        #[arg(default_value = "openrouter")]
        provider: String,
        #[arg(long, default_value = "default")]
        label: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let store = Store::open(&default_db_path()?).await?;
    // The interface language chosen with /language (or `settings set language`).
    if let Ok(Some(code)) = store.get_setting(LANGUAGE_SETTING).await
        && let Some(lang) = Lang::parse(&code)
    {
        set_lang(lang);
    }
    let mut out = std::io::stdout();
    let Some(command) = cli.command else {
        let result = run::run(&store, run::RunArgs::default()).await;
        store.close().await;
        return result;
    };
    let result = match command {
        Command::Auth { action } => match action {
            AuthAction::Login { provider, label } => {
                let key = rpassword::prompt_password(auth::key_prompt(&provider))?;
                auth::login(&store, &provider, &label, &key, &mut out).await
            }
            AuthAction::List => auth::list(&store, &mut out).await,
            AuthAction::Logout { provider, label } => {
                auth::logout(&store, &provider, &label, &mut out).await.map(|_| ())
            }
        },
        Command::Models { all } => list_models(!all).await,
        Command::Ask { model, question } => ask(&store, &model, &question).await,
        Command::Run { idea, dir, model, boss_model, worker_model, security_model, maximum } => {
            run::run(
                &store,
                run::RunArgs {
                    idea: Some(idea),
                    dir: Some(dir),
                    model,
                    boss_model,
                    worker_model,
                    security_model,
                    maximum,
                },
            )
            .await
        }
        Command::Settings { action } => match action {
            SettingsAction::List => match load_limits(&store).await {
                Ok(l) => {
                    let fallback = l
                        .fallback_model
                        .map(|m| wardcode_llm::providers::spec_of(&m))
                        .unwrap_or_else(|| "off".into());
                    println!(
                        "max_rounds        = {}\nbudget_usd        = {}\nmax_turns         = {}\nmax_task_requests = {}\nfallback_model    = {fallback}",
                        l.max_rounds, l.budget_usd, l.max_turns, l.max_task_requests
                    );
                    Ok(())
                }
                Err(e) => Err(anyhow::anyhow!(e)),
            },
            SettingsAction::Set { key, value } if key == LANGUAGE_SETTING => match Lang::parse(&value) {
                Some(lang) => store.set_setting(LANGUAGE_SETTING, lang.code()).await.map(|_| println!("language = {}", lang.code())).map_err(Into::into),
                None => Err(anyhow::anyhow!(trf("unknown language {value}; known: en, uk, ru, de", &[("value", &value)]))),
            },
            SettingsAction::Set { key, value } => save_limit(&store, &key, &value)
                .await
                .map(|_| println!("{key} = {value} (known keys: {})", LIMIT_KEYS.join(", ")))
                .map_err(|e| anyhow::anyhow!(e)),
        },
        Command::Mcp { action } => run_mcp(&store, action, &mut out).await,
    };
    store.close().await;
    result
}

async fn run_mcp(store: &Store, action: McpAction, out: &mut impl std::io::Write) -> Result<()> {
    match action {
        McpAction::Add { name, secret_env, secret, command } => {
            let (program, args) = command.split_first().expect("clap requires at least one word");
            // Asked for here, not in the module, so the key never passes through a
            // place that also prints.
            let key = if secret {
                Some(rpassword::prompt_password(format!(
                    "{} ",
                    mcp::trf_key_prompt(&name)
                ))?)
            } else {
                None
            };
            mcp::add(store, &name, program, args.to_vec(), secret_env, key.as_deref(), out).await
        }
        McpAction::List => mcp::list(store, out).await,
        McpAction::Grant { name, roles } => {
            let roles = mcp::parse_roles(&roles)?;
            mcp::grant(store, &name, &roles, out).await
        }
        McpAction::Revoke { name, roles } => {
            let roles = mcp::parse_roles(&roles)?;
            mcp::revoke(store, &name, &roles, out).await
        }
        McpAction::Write { name, allowed } => {
            let on = match allowed.trim().to_lowercase().as_str() {
                "on" | "yes" | "true" => true,
                "off" | "no" | "false" => false,
                other => anyhow::bail!(trf("say on or off, not {other}", &[("other", other)])),
            };
            mcp::set_write(store, &name, on, out).await
        }
        McpAction::Enable { name } => mcp::set_enabled(store, &name, true, out).await,
        McpAction::Disable { name } => mcp::set_enabled(store, &name, false, out).await,
        McpAction::Test { name } => mcp::test(store, &name, out).await,
        McpAction::Remove { name } => mcp::remove(store, &name, out).await,
        McpAction::Log => mcp::log(store, out).await,
        // Nothing may be printed from here on: stdout belongs to the protocol.
        McpAction::Serve { allow_spending } => mcp::serve(store, allow_spending).await,
    }
}

async fn list_models(free_only: bool) -> Result<()> {
    let text = Catalog::fetch(MODELS_DEV_URL).await?;
    let catalog = Catalog::from_json(&text)?;
    let models = catalog.models("openrouter", free_only);
    for m in &models {
        println!("openrouter/{:<60} {}", m.id, m.name);
    }
    println!("{} models (tool calling supported{})", models.len(), if free_only { ", free" } else { "" });
    Ok(())
}

async fn ask(store: &Store, model: &str, question: &str) -> Result<()> {
    let model = run::model_id(model)?;
    let (provider, _) = wardcode_llm::providers::split_team_model(&model);
    let key = keys::resolve_key(store, provider.id, std::env::var(provider.env).ok()).await?;
    let client = wardcode_llm::providers::MultiClient::new(&[(provider.id.to_string(), key)]);
    let resp = client
        .chat(ChatRequest { model, messages: vec![ChatMessage::user(question)], tools: vec![] })
        .await?;
    println!("{}", resp.content.unwrap_or_default());
    Ok(())
}
