//! The other half of item 9: WardCode as an MCP server.
//!
//! An outside client — Claude Code, Cursor — launches `wardcode mcp serve` as a
//! child process and can then read what the team has done: projects, tasks, the
//! Security findings, what runs cost, and which external tools the agents called.
//!
//! **Read-only by default, on purpose.** The outside client is a program, and what
//! it asks for is not shown to the owner as it happens. So nothing here starts a
//! container, writes a file or spends money unless the owner said so when starting
//! the server. `wardcode_ask` costs money and appears only with `--allow-spending`.
//! Starting a whole team run from outside is deliberately absent: there would be
//! nowhere to show its progress and no way for the owner to stop it, and that needs
//! its own design rather than a tool slipped in here.
//!
//! Transport is stdio, so there is no socket at all — stricter than the project's
//! rule of binding servers to `127.0.0.1`. Nothing but protocol messages may go to
//! stdout, so this file never prints.

use std::sync::Arc;

use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestMethod, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    Implementation, JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities,
    ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer};
use wardcode_store::Store;

/// What the outside client may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ServePolicy {
    /// Allow tools that spend the owner's money. Off unless asked for: the default
    /// has to be the safe one, because the outside client is a program and what it
    /// does is not shown to the owner as it happens.
    pub allow_spending: bool,
}

/// Answers an outside MCP client from the WardCode database.
#[derive(Clone)]
pub struct WardCodeServer {
    store: Store,
    policy: ServePolicy,
    /// Answers `wardcode_ask`. `None` means the tool is not offered at all, which is
    /// the case whenever spending was not allowed.
    asker: Option<Arc<dyn Asker>>,
}

/// One question to a model. Kept behind a trait so this crate does not depend on the
/// model clients, and so a test can answer without spending anything.
pub trait Asker: Send + Sync {
    fn call(&self, model: &str, question: &str) -> crate::BoxFuture<'_, Result<String, String>>;
}

impl WardCodeServer {
    /// A read-only server: it can look at the database and nothing else.
    pub fn read_only(store: Store) -> Self {
        Self { store, policy: ServePolicy::default(), asker: None }
    }

    /// Additionally offer `wardcode_ask`, which spends the owner's money.
    pub fn with_spending(mut self, asker: Arc<dyn Asker>) -> Self {
        self.policy.allow_spending = true;
        self.asker = Some(asker);
        self
    }

    pub fn policy(&self) -> ServePolicy {
        self.policy
    }

    /// The tools this server offers, which depends on what the owner allowed.
    pub fn tools(&self) -> Vec<Tool> {
        let mut tools = vec![
            reading("wardcode_projects", "List the projects WardCode has worked on: id, name, idea and how many tasks are done.", no_args()),
            reading("wardcode_tasks", "The tasks of one project, with their status and how many rounds of rework each took.", project_arg()),
            reading("wardcode_findings", "What the Security agent found in one project, open and closed.", project_arg()),
            reading("wardcode_runs", "The runs of one project: when, how many model requests, tokens, cost and why each stopped.", project_arg()),
            reading("wardcode_external_calls", "Which external MCP tools the agents of one project called, with arguments and results.", project_arg()),
        ];
        if self.policy.allow_spending {
            tools.push(Tool::new(
                "wardcode_ask",
                "Ask one model one question and get the answer. This spends the owner's money.",
                object_schema(serde_json::json!({
                    "model": {"type": "string", "description": "provider/model, e.g. openrouter/<id>:free"},
                    "question": {"type": "string"}
                }), &["model", "question"]),
            ).with_annotations(ToolAnnotations::new().read_only(false)));
        }
        tools
    }

    /// Answer one tool call. Public so the answers can be checked directly, without
    /// standing up a protocol conversation to reach them.
    pub async fn answer(&self, name: &str, arguments: Option<&JsonObject>) -> Result<String, String> {
        let project = || -> Result<String, String> {
            arguments
                .and_then(|a| a.get("project"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .ok_or_else(|| "give the project id; wardcode_projects lists them".to_string())
        };
        let fail = |e: wardcode_store::StoreError| e.to_string();

        match name {
            "wardcode_projects" => {
                let sessions = self.store.sessions(None).await.map_err(fail)?;
                if sessions.is_empty() {
                    return Ok("No projects yet.".into());
                }
                Ok(sessions
                    .iter()
                    .map(|s| {
                        format!(
                            "{}  {}  tasks {}/{}  idea: {}",
                            s.id,
                            s.label(),
                            s.tasks_done,
                            s.tasks_total,
                            cut(&s.idea, 120)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "wardcode_tasks" => {
                let tasks = self.store.tasks(&project()?).await.map_err(fail)?;
                if tasks.is_empty() {
                    return Ok("This project has no tasks yet.".into());
                }
                Ok(tasks
                    .iter()
                    .map(|t| format!("#{} [{}] {}  rounds {}", t.id, t.status, t.title, t.rounds))
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "wardcode_findings" => {
                let findings = self.store.findings(&project()?).await.map_err(fail)?;
                if findings.is_empty() {
                    return Ok("Security reported nothing in this project.".into());
                }
                Ok(findings
                    .iter()
                    .map(|f| {
                        let closed = f.closed_note.as_deref().unwrap_or("");
                        format!("#{} [{}] {}\n  {}\n  {closed}", f.id, f.status, f.title, cut(&f.details, 400))
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "wardcode_runs" => {
                let runs = self.store.runs(&project()?).await.map_err(fail)?;
                if runs.is_empty() {
                    return Ok("This project has not been run yet.".into());
                }
                Ok(runs
                    .iter()
                    .map(|r| {
                        let why = r.stop_reason.as_deref().unwrap_or("still going");
                        format!("#{}  {} requests  {} tokens  ${:.4}  {why}", r.id, r.requests, r.tokens, r.cost)
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "wardcode_external_calls" => {
                let calls = self.store.mcp_calls(&project()?).await.map_err(fail)?;
                if calls.is_empty() {
                    return Ok("No external tool was called in this project.".into());
                }
                Ok(calls
                    .iter()
                    .map(|c| {
                        let mark = if c.ok { "ok" } else { "refused" };
                        format!("[{mark}] {} · {}__{} {} → {}", c.role, c.server, c.tool, c.arguments, c.result)
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "wardcode_ask" => {
                // Unreachable through tools/list when spending is off, but a client
                // can still ask by name, so the gate is here too and not only there.
                let Some(asker) = &self.asker else {
                    return Err("this server was started without --allow-spending, so it cannot ask a model".into());
                };
                let get = |key: &str| {
                    arguments
                        .and_then(|a| a.get(key))
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| format!("give {key}"))
                };
                asker.call(get("model")?, get("question")?).await
            }
            other => Err(format!("unknown tool {other}")),
        }
    }
}

impl ServerHandler for WardCodeServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("wardcode", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "WardCode: three agents (Boss, Worker, Security) building a project. These tools read what \
                 they have done. Start with wardcode_projects to get a project id.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult { tools: self.tools(), ..Default::default() })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let known = self.tools().iter().any(|t| t.name == request.name) || request.name == "wardcode_ask";
        if !known {
            // An unknown tool is a protocol fault, not a tool that failed.
            return Err(McpError::method_not_found::<CallToolRequestMethod>());
        }
        let result = match self.answer(&request.name, request.arguments.as_ref()).await {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            // The caller should read why, so this is a result carrying isError and
            // not a protocol error, whose message clients hide.
            Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
        };
        Ok(result.into())
    }
}

fn reading(name: &'static str, description: &'static str, schema: Arc<JsonObject>) -> Tool {
    Tool::new(name, description, schema).with_annotations(ToolAnnotations::new().read_only(true))
}

fn object_schema(properties: serde_json::Value, required: &[&str]) -> Arc<JsonObject> {
    let value = serde_json::json!({
        "type": "object",
        "properties": properties,
        "required": required,
    });
    match value {
        serde_json::Value::Object(map) => Arc::new(map),
        _ => unreachable!("the literal above is an object"),
    }
}

fn no_args() -> Arc<JsonObject> {
    object_schema(serde_json::json!({}), &[])
}

fn project_arg() -> Arc<JsonObject> {
    object_schema(
        serde_json::json!({"project": {"type": "string", "description": "project id from wardcode_projects"}}),
        &["project"],
    )
}

/// Keep an answer readable: a client pays for every character it is sent.
fn cut(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    chars[..max].iter().collect::<String>() + "…"
}

/// Answer an outside client over stdio until it closes the connection.
///
/// Kept here so the caller needs no dependency on the protocol library, and so the
/// rule that stdout carries nothing but protocol messages is enforced in one place.
pub async fn run_stdio(server: WardCodeServer) -> Result<(), String> {
    use rmcp::ServiceExt;

    let running = server.serve(rmcp::transport::stdio()).await.map_err(|e| e.to_string())?;
    running.waiting().await.map_err(|e| e.to_string())?;
    Ok(())
}
