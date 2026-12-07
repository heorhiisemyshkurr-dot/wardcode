//! `wardcode mcp …` — external MCP servers and who may use them (item 9, D-069).
//!
//! A server runs on the host, never inside an agent's container, so its key stays
//! out of the sandbox. Which role may use it is decided here and enforced on the
//! host, not asked of the agent.

use std::io::Write;

use anyhow::{Result, bail};
use wardcode_core::mcp::{secret_provider, to_config};
use wardcode_mcp::{McpHub, McpServerConfig};
use wardcode_sandbox::Role;
use wardcode_store::{McpServerRow, Store};

use crate::i18n::{tr, trf};

/// Read a role list: `boss,worker`, or `all` for every role.
pub fn parse_roles(text: &str) -> Result<Vec<Role>> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("all") {
        return Ok(Role::ALL.to_vec());
    }
    let mut roles = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match Role::parse(part) {
            Some(role) if !roles.contains(&role) => roles.push(role),
            Some(_) => {}
            None => bail!("{}", trf("no role named \"{role}\"; use boss, worker, security or all", &[("role", part)])),
        }
    }
    if roles.is_empty() {
        bail!("{}", tr("name at least one role: boss, worker, security or all"));
    }
    Ok(roles)
}

/// Add a server, or replace one of the same name. Grants start empty: a server that
/// was just added reaches no agent until the owner says which.
pub async fn add(
    store: &Store,
    name: &str,
    command: &str,
    args: Vec<String>,
    secret_env: Option<String>,
    secret: Option<&str>,
    out: &mut impl Write,
) -> Result<()> {
    McpServerConfig::check_name(name).map_err(|e| anyhow::anyhow!(e))?;
    if command.trim().is_empty() {
        bail!("{}", tr("a server needs a command to run"));
    }

    let kept = store.mcp_server(name).await?;
    let row = McpServerRow {
        name: name.to_string(),
        command: command.to_string(),
        args,
        secret_env: secret_env.clone(),
        // Replacing a server keeps the grants it already had; a new one has none.
        roles: kept.as_ref().map(|k| k.roles.clone()).unwrap_or_default(),
        write_ok: kept.as_ref().is_some_and(|k| k.write_ok),
        enabled: kept.as_ref().is_none_or(|k| k.enabled),
    };
    store.save_mcp_server(&row).await?;

    if let Some(secret) = secret {
        let secret = secret.trim();
        if secret.is_empty() {
            bail!("{}", tr("the key is empty; nothing was saved"));
        }
        store.save_credential(&secret_provider(name), "default", secret).await?;
    }

    writeln!(out, "{}", trf("Added MCP server \"{name}\".", &[("name", name)]))?;
    if row.roles.is_empty() {
        writeln!(
            out,
            "{}",
            trf("No agent can use it yet. Grant it: wardcode mcp grant {name} worker", &[("name", name)])
        )?;
    }
    if secret_env.is_some() && secret.is_none() {
        writeln!(
            out,
            "{}",
            trf("It expects a key. Add one: wardcode mcp add {name} --secret …", &[("name", name)])
        )?;
    }
    Ok(())
}

/// Show every configured server: its command, who may use it, and whether it holds a
/// key. The key itself is never printed, only its masked form.
pub async fn list(store: &Store, out: &mut impl Write) -> Result<()> {
    let servers = store.mcp_servers().await?;
    if servers.is_empty() {
        writeln!(out, "{}", tr("No MCP servers. Add one: wardcode mcp add <name> -- <command>"))?;
        return Ok(());
    }
    let credentials = store.list_credentials().await?;
    for row in &servers {
        let command = if row.args.is_empty() {
            row.command.clone()
        } else {
            format!("{} {}", row.command, row.args.join(" "))
        };
        let roles = if row.roles.is_empty() { tr("nobody").to_string() } else { row.roles.join(", ") };
        writeln!(out, "{}  {command}", row.name)?;
        writeln!(out, "  {}: {roles}", tr("may use it"))?;
        writeln!(
            out,
            "  {}: {}",
            tr("may change things outside"),
            if row.write_ok { tr("yes, except Security") } else { tr("no, reading only") }
        )?;
        if let Some(var) = &row.secret_env {
            let found = credentials.iter().find(|c| c.provider == secret_provider(&row.name) && c.active);
            let shown = match found {
                Some(c) => c.masked.clone(),
                None => tr("not saved").to_string(),
            };
            writeln!(out, "  {}: {var} = {shown}", tr("key"))?;
        }
        if !row.enabled {
            writeln!(out, "  {}", tr("turned off"))?;
        }
    }
    Ok(())
}

/// Give roles access to a server. Replaces whatever was granted before, so what is
/// printed is the whole truth and not a diff the owner has to add up.
pub async fn grant(store: &Store, name: &str, roles: &[Role], out: &mut impl Write) -> Result<()> {
    let Some(row) = store.mcp_server(name).await? else {
        bail!("{}", trf("no MCP server named \"{name}\"", &[("name", name)]));
    };
    let ids: Vec<String> = roles.iter().map(|r| r.id().to_string()).collect();
    store.set_mcp_roles(name, &ids).await?;
    writeln!(out, "{}", trf("\"{name}\" can now be used by: {roles}", &[("name", name), ("roles", &ids.join(", "))]))?;
    if row.write_ok && roles.contains(&Role::Security) {
        writeln!(out, "{}", tr("Security may read through it but never change anything outside."))?;
    }
    Ok(())
}

/// Take a server away from roles. The rest keep it.
pub async fn revoke(store: &Store, name: &str, roles: &[Role], out: &mut impl Write) -> Result<()> {
    let Some(row) = store.mcp_server(name).await? else {
        bail!("{}", trf("no MCP server named \"{name}\"", &[("name", name)]));
    };
    let left: Vec<String> = row.roles.iter().filter(|id| !roles.iter().any(|r| r.id() == id.as_str())).cloned().collect();
    store.set_mcp_roles(name, &left).await?;
    if left.is_empty() {
        writeln!(out, "{}", trf("\"{name}\" is now used by nobody.", &[("name", name)]))?;
    } else {
        writeln!(out, "{}", trf("\"{name}\" is now used by: {roles}", &[("name", name), ("roles", &left.join(", "))]))?;
    }
    Ok(())
}

/// Allow or forbid tools that change something outside.
pub async fn set_write(store: &Store, name: &str, allowed: bool, out: &mut impl Write) -> Result<()> {
    if !store.set_mcp_write_ok(name, allowed).await? {
        bail!("{}", trf("no MCP server named \"{name}\"", &[("name", name)]));
    }
    if allowed {
        writeln!(out, "{}", trf("\"{name}\" may now change things outside.", &[("name", name)]))?;
        writeln!(out, "{}", tr("Each call is not asked about; every one is written to the log (wardcode mcp log)."))?;
        writeln!(out, "{}", tr("Security still only reads."))?;
    } else {
        writeln!(out, "{}", trf("\"{name}\" is now read-only for everyone.", &[("name", name)]))?;
    }
    Ok(())
}

/// Turn a server on or off without forgetting how it was set up.
pub async fn set_enabled(store: &Store, name: &str, on: bool, out: &mut impl Write) -> Result<()> {
    if !store.set_mcp_enabled(name, on).await? {
        bail!("{}", trf("no MCP server named \"{name}\"", &[("name", name)]));
    }
    let text = if on { "\"{name}\" is on." } else { "\"{name}\" is off; its tools reach no agent." };
    writeln!(out, "{}", trf(text, &[("name", name)]))?;
    Ok(())
}

/// Start the server, read its tools, print them, stop. Nothing is saved: this only
/// answers "does it work, and what does it offer".
pub async fn test(store: &Store, name: &str, out: &mut impl Write) -> Result<()> {
    let Some(row) = store.mcp_server(name).await? else {
        bail!("{}", trf("no MCP server named \"{name}\"", &[("name", name)]));
    };
    let secret = store.active_secret(&secret_provider(name)).await?;
    let mut hub = McpHub::new();
    writeln!(out, "{}", trf("Starting \"{name}\"…", &[("name", name)]))?;
    match hub.add(to_config(&row), secret.as_deref()).await {
        Ok(0) => writeln!(out, "{}", tr("It answered, but offers no tools."))?,
        Ok(_) => {
            writeln!(out, "{}", tr("It answered. Tools:"))?;
            for tool in hub.all_tools() {
                let kind = if tool.read_only { tr("reads") } else { tr("changes things") };
                writeln!(out, "  {}  [{kind}]  {}", tool.full_name, tool.def.description)?;
            }
            writeln!(out, "{}", tr("\"reads\" and \"changes things\" are what the server says about itself, not a guarantee."))?;
        }
        Err(e) => bail!("{e}"),
    }
    hub.remove(name);
    Ok(())
}

/// Forget a server, and its key with it.
pub async fn remove(store: &Store, name: &str, out: &mut impl Write) -> Result<()> {
    if !store.delete_mcp_server(name).await? {
        bail!("{}", trf("no MCP server named \"{name}\"", &[("name", name)]));
    }
    let had_key = store.delete_credential(&secret_provider(name), "default").await?;
    writeln!(out, "{}", trf("Removed MCP server \"{name}\".", &[("name", name)]))?;
    if had_key {
        writeln!(out, "{}", tr("Its key was deleted too."))?;
    }
    Ok(())
}

/// What the agents actually did outside, newest project first.
///
/// This is the point of the whole arrangement: permission is granted once, when the
/// server is set up, so what was done with it has to stay readable afterwards.
pub async fn log(store: &Store, out: &mut impl Write) -> Result<()> {
    let sessions = store.sessions(None).await?;
    let Some(session) = sessions.first() else {
        writeln!(out, "{}", tr("No projects yet, so nothing has been called."))?;
        return Ok(());
    };
    let calls = store.mcp_calls(&session.id).await?;
    if calls.is_empty() {
        writeln!(
            out,
            "{}",
            trf("No external tool was called in \"{project}\".", &[("project", session.label())])
        )?;
        return Ok(());
    }
    writeln!(out, "{}", trf("External calls in \"{project}\":", &[("project", session.label())]))?;
    for call in &calls {
        let mark = if call.ok { "ok " } else { "err" };
        writeln!(out, "  [{mark}] {} · {}__{} · {}", call.role, call.server, call.tool, call.arguments)?;
        if !call.result.is_empty() {
            writeln!(out, "         → {}", call.result)?;
        }
    }
    Ok(())
}

/// Prompt for a server's key, hidden like every other key prompt.
pub fn trf_key_prompt(name: &str) -> String {
    trf("Key for MCP server \"{name}\" (input is hidden):", &[("name", name)])
}

/// Answers `wardcode_ask` for an outside MCP client, when the owner allowed
/// spending. Separate from the server itself so that crate does not need to know
/// about model providers or where keys are kept.
pub struct StoreAsker {
    store: Store,
}

impl StoreAsker {
    pub fn new(store: Store) -> Self {
        Self { store }
    }
}

impl wardcode_mcp::serve::Asker for StoreAsker {
    fn call(&self, model: &str, question: &str) -> wardcode_mcp::BoxFuture<'_, Result<String, String>> {
        let (model, question) = (model.to_string(), question.to_string());
        Box::pin(async move {
            let model = crate::run::model_id(&model).map_err(|e| e.to_string())?;
            let (provider, _) = wardcode_llm::providers::split_team_model(&model);
            let key = crate::keys::resolve_key(&self.store, provider.id, std::env::var(provider.env).ok())
                .await
                .map_err(|e| e.to_string())?;
            let client = wardcode_llm::providers::MultiClient::new(&[(provider.id.to_string(), key)]);
            let answer = wardcode_llm::LlmClient::chat(
                &client,
                wardcode_llm::ChatRequest {
                    model,
                    messages: vec![wardcode_llm::ChatMessage::user(question)],
                    tools: vec![],
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            Ok(answer.content.unwrap_or_default())
        })
    }
}

/// `wardcode mcp serve`: answer an outside MCP client over stdio until it closes
/// the connection.
///
/// Nothing may be written to stdout here but protocol messages, so this prints
/// nothing — not even a greeting.
pub async fn serve(store: &Store, allow_spending: bool) -> Result<()> {
    let mut server = wardcode_mcp::serve::WardCodeServer::read_only(store.clone());
    if allow_spending {
        server = server.with_spending(std::sync::Arc::new(StoreAsker::new(store.clone())));
    }
    wardcode_mcp::serve::run_stdio(server).await.map_err(|e| anyhow::anyhow!(e))
}
