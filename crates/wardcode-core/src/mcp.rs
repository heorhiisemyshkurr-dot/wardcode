//! Turning the owner's saved MCP servers into live connections for a run (item 9).
//!
//! The servers run on the host. Their keys are read here, on the host, and handed to
//! the server processes; they never enter an agent's container (`D-022`).

use wardcode_mcp::{McpHub, McpServerConfig};
use wardcode_sandbox::Role;
use wardcode_store::{McpServerRow, Store};

/// The credentials provider one server's key is stored under.
pub fn secret_provider(name: &str) -> String {
    format!("mcp:{name}")
}

/// Turn a stored row into what the hub needs.
///
/// An unknown role id is dropped rather than failing: a row written by a newer
/// version of WardCode must not stop an older one from starting.
pub fn to_config(row: &McpServerRow) -> McpServerConfig {
    McpServerConfig {
        name: row.name.clone(),
        command: row.command.clone(),
        args: row.args.clone(),
        secret_env: row.secret_env.clone(),
        roles: row.roles.iter().filter_map(|r| Role::parse(r)).collect(),
        write_ok: row.write_ok,
    }
}

/// Connect every server that is on and that some role was granted.
///
/// Returns the hub and whatever went wrong. A server that will not start is
/// reported and skipped: one broken server must not stop the team from working,
/// the same way a failing model is retried rather than ending the run.
pub async fn connect_all(store: &Store) -> (McpHub, Vec<String>) {
    let mut hub = McpHub::new();
    let rows = match store.mcp_servers().await {
        Ok(rows) => rows,
        Err(e) => return (hub, vec![e.to_string()]),
    };
    let mut problems = Vec::new();
    for row in rows.iter().filter(|r| r.enabled && !r.roles.is_empty()) {
        let secret = store.active_secret(&secret_provider(&row.name)).await.ok().flatten();
        if let Err(e) = hub.add(to_config(row), secret.as_deref()).await {
            problems.push(e);
        }
    }
    (hub, problems)
}
