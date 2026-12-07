//! MCP (Model Context Protocol) for WardCode: item 9.
//!
//! This module is the **client**: external MCP servers run on the host and their
//! tools are offered to agents, chosen per role.
//!
//! Why a server runs on the host and never inside an agent's container: `D-022`
//! forbids WardCode keys in containers. A server's secret would otherwise be handed
//! to exactly the agent the sandbox exists to contain. The agent asks, the host
//! calls out, only the result crosses back.
//!
//! The protocol has two eras (D-069): `2026-07-28` and later carry the version in
//! every request's `_meta`, while `2025-11-25` and earlier use the `initialize`
//! handshake. [`ClientLifecycleMode::Auto`] performs the prescribed `server/discover`
//! probe and the fallback, so WardCode does not do it by hand.

pub mod config;
pub mod serve;

pub use config::{McpServerConfig, PREFIX, parse_tool_name, tool_name};

/// Re-exported so a caller can implement [`McpLink`] without depending on `rmcp`.
pub use rmcp::model::JsonObject;

use std::collections::HashMap;
use std::sync::Arc;

use rmcp::model::{CallToolRequestParams, ProtocolVersion, Tool};
use rmcp::service::RunningService;
use rmcp::transport::TokioChildProcess;
use rmcp::{ClientLifecycleMode, ClientServiceExt, RoleClient};
use wardcode_llm::ToolDef;
use wardcode_sandbox::Role;

/// One tool offered by one connected server.
#[derive(Debug, Clone)]
pub struct McpTool {
    /// The name agents call: `mcp__<server>__<tool>`.
    pub full_name: String,
    pub server: String,
    /// The name the server itself knows it by.
    pub tool: String,
    pub def: ToolDef,
    /// The server's `readOnlyHint`.
    ///
    /// A **hint**, not a guarantee: the specification says annotations are not
    /// guaranteed to describe behaviour faithfully, so a server is free to call a
    /// write a read. What actually protects the owner is that they add only servers
    /// they trust; this flag catches honest mistakes, not lies.
    pub read_only: bool,
}

/// A connected server, seen only as "something a tool can be called on".
///
/// The live implementation talks the protocol. A test substitutes its own, so the
/// wiring around MCP — the role filter, the call trail, how a failure reaches the
/// model — can be checked without starting a child process. The protocol itself is
/// tested against a real server in `tests/client.rs`.
pub trait McpLink: Send + Sync {
    fn call(&self, tool: &str, arguments: Option<JsonObject>) -> BoxFuture<'_, Result<ToolOutcome, String>>;
}

/// What a tool answered: its text, and whether the tool itself failed.
///
/// A failing tool is a normal result carrying `isError`, which is not the same as the
/// call never arriving; both end up as an `Err` to the model, but only the second
/// means the server is in trouble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutcome {
    pub text: String,
    pub is_error: bool,
}

pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

struct Connected {
    config: McpServerConfig,
    link: Arc<dyn McpLink>,
}

/// A live connection over the protocol.
struct LiveLink {
    service: RunningService<RoleClient, ()>,
}

impl McpLink for LiveLink {
    fn call(&self, tool: &str, arguments: Option<JsonObject>) -> BoxFuture<'_, Result<ToolOutcome, String>> {
        let mut params = CallToolRequestParams::new(tool.to_string());
        if let Some(map) = arguments {
            params = params.with_arguments(map);
        }
        Box::pin(async move {
            let result = self.service.call_tool(params).await.map_err(|e| e.to_string())?;
            let text = result
                .content
                .iter()
                .filter_map(|c| c.as_text().map(|t| t.text.as_str()))
                .collect::<Vec<_>>()
                .join("\n");
            let text = if !text.is_empty() {
                text
            } else {
                match &result.structured_content {
                    Some(v) => v.to_string(),
                    None => "(no output)".to_string(),
                }
            };
            Ok(ToolOutcome { text, is_error: result.is_error.unwrap_or(false) })
        })
    }
}

/// Live MCP connections and the tools they offer.
#[derive(Default)]
pub struct McpHub {
    servers: HashMap<String, Connected>,
    tools: Vec<McpTool>,
}

impl McpHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// True for a name belonging to an MCP tool, so a caller can route it here
    /// without knowing which servers are connected.
    pub fn is_mcp_tool(name: &str) -> bool {
        parse_tool_name(name).is_some()
    }

    /// Connect one server and read its tool list, returning how many tools it gave.
    ///
    /// `secret` is handed to the child process in the environment variable the config
    /// names; it stays on the host. An error here must not end a run: the caller
    /// reports it and carries on without that server's tools.
    pub async fn add(
        &mut self,
        config: McpServerConfig,
        secret: Option<&str>,
    ) -> Result<usize, String> {
        McpServerConfig::check_name(&config.name)?;
        if self.servers.contains_key(&config.name) {
            return Err(format!("server {} is already connected", config.name));
        }

        let mut command = tokio::process::Command::new(&config.command);
        command.args(&config.args);
        if let (Some(var), Some(value)) = (config.secret_env.as_deref(), secret) {
            command.env(var, value);
        }

        let transport = TokioChildProcess::new(command)
            .map_err(|e| format!("cannot start {}: {e}", config.name))?;
        let lifecycle = ClientLifecycleMode::Auto {
            preferred_versions: vec![ProtocolVersion::LATEST],
            legacy_version: Some(ProtocolVersion::V_2025_11_25),
        };
        let service = ()
            .serve_with_lifecycle(transport, lifecycle)
            .await
            .map_err(|e| format!("cannot connect to {}: {e}", config.name))?;
        let listed = service
            .list_all_tools()
            .await
            .map_err(|e| format!("{} gave no tool list: {e}", config.name))?;

        let tools: Vec<McpTool> = listed.iter().map(|t| to_mcp_tool(&config.name, t)).collect();
        let added = tools.len();
        self.insert(config, tools, Arc::new(LiveLink { service }));
        Ok(added)
    }

    /// Put a server and its tools in, with whatever answers calls on it.
    ///
    /// [`McpHub::add`] uses this after connecting. A test uses it with its own
    /// [`McpLink`] to check the wiring without a child process.
    pub fn insert(&mut self, config: McpServerConfig, tools: Vec<McpTool>, link: Arc<dyn McpLink>) {
        self.tools.extend(tools);
        self.servers.insert(config.name.clone(), Connected { config, link });
    }

    /// The tools `role` may see.
    ///
    /// The filter is here, on the host. An agent is never shown a tool it was not
    /// granted, because a prohibition written into a prompt is not a prohibition.
    pub fn tools_for(&self, role: Role) -> Vec<ToolDef> {
        self.visible(role).map(|t| t.def.clone()).collect()
    }

    fn visible(&self, role: Role) -> impl Iterator<Item = &McpTool> {
        self.tools.iter().filter(move |t| match self.servers.get(&t.server) {
            Some(server) => server.config.allows(role) && (t.read_only || server.config.may_write(role)),
            None => false,
        })
    }

    /// Call an MCP tool on behalf of `role`.
    ///
    /// `Err` is a message for the model, never a reason to stop the run.
    pub async fn call(
        &self,
        role: Role,
        full_name: &str,
        arguments: serde_json::Value,
    ) -> Result<String, String> {
        let Some(tool) = self.visible(role).find(|t| t.full_name == full_name) else {
            return Err(format!("tool {full_name} is not available to {}", role.id()));
        };
        let server = self
            .servers
            .get(&tool.server)
            .ok_or_else(|| format!("server {} is not connected", tool.server))?;

        let arguments = match arguments {
            serde_json::Value::Object(map) => Some(map),
            serde_json::Value::Null => None,
            other => return Err(format!("arguments must be a JSON object, got {other}")),
        };
        let outcome = server
            .link
            .call(&tool.tool, arguments)
            .await
            .map_err(|e| format!("{full_name} failed: {e}"))?;

        // A failing tool answers with a normal result carrying isError; only a
        // protocol fault arrives as an error, and that was handled above.
        if outcome.is_error { Err(outcome.text) } else { Ok(outcome.text) }
    }

    /// Forget a server and its tools: it died, or the owner turned it off.
    pub fn remove(&mut self, name: &str) {
        self.servers.remove(name);
        self.tools.retain(|t| t.server != name);
    }

    pub fn is_connected(&self, name: &str) -> bool {
        self.servers.contains_key(name)
    }

    pub fn all_tools(&self) -> &[McpTool] {
        &self.tools
    }
}

fn to_mcp_tool(server: &str, tool: &Tool) -> McpTool {
    let read_only = tool.annotations.as_ref().and_then(|a| a.read_only_hint).unwrap_or(false);
    let full_name = tool_name(server, &tool.name);
    McpTool {
        def: ToolDef {
            name: full_name.clone(),
            description: tool.description.as_deref().unwrap_or("").to_string(),
            parameters: serde_json::Value::Object((*tool.input_schema).clone()),
        },
        full_name,
        server: server.to_string(),
        tool: tool.name.to_string(),
        read_only,
    }
}

impl McpTool {
    /// Build a tool description by hand, for tests and for the server half.
    pub fn new(server: &str, tool: &str, description: &str, read_only: bool) -> Self {
        let full_name = tool_name(server, tool);
        Self {
            def: ToolDef {
                name: full_name.clone(),
                description: description.to_string(),
                parameters: serde_json::json!({"type": "object", "properties": {}}),
            },
            full_name,
            server: server.to_string(),
            tool: tool.to_string(),
            read_only,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_names_are_told_apart_from_built_in_tools() {
        assert!(McpHub::is_mcp_tool("mcp__github__create_issue"));
        for name in ["read_file", "run_command", "web_search", "look", "mcp__github"] {
            assert!(!McpHub::is_mcp_tool(name), "{name} is not an MCP tool");
        }
    }

    #[test]
    fn an_empty_hub_offers_nothing_to_anyone() {
        let hub = McpHub::new();
        for role in Role::ALL {
            assert!(hub.tools_for(role).is_empty());
        }
    }

    #[test]
    fn the_latest_protocol_version_is_the_modern_era() {
        // Guards the dual-era assumption in D-069: if the SDK's default moves on,
        // this fails and the design note gets re-read rather than silently rotting.
        assert_eq!(ProtocolVersion::LATEST, ProtocolVersion::V_2026_07_28);
    }
}
