//! A real MCP server over stdio, used as a test fixture.
//!
//! It exists so the client half is tested against an actual protocol conversation
//! rather than a mock of one. Three tools, chosen to cover what the client has to
//! tell apart:
//!
//! - `peek` — `readOnlyHint: true`, succeeds. Security may see this one.
//! - `poke` — `readOnlyHint: false`, succeeds. Only a role granted writes sees it.
//! - `boom` — fails the way a tool is supposed to fail: a normal result carrying
//!   `isError: true`, not a JSON-RPC error.
//!
//! Nothing but protocol messages may go to stdout (the spec is explicit), so this
//! file never prints.

use std::sync::Arc;

use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestMethod, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    Implementation, JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities,
    ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::transport::stdio;
use rmcp::{ErrorData as McpError, RoleServer, ServiceExt};

#[derive(Clone)]
struct FakeServer;

fn schema() -> Arc<JsonObject> {
    let value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
    });
    match value {
        serde_json::Value::Object(map) => Arc::new(map),
        _ => unreachable!("the literal above is an object"),
    }
}

fn tool(name: &'static str, description: &'static str, read_only: bool) -> Tool {
    Tool::new(name, description, schema())
        .with_annotations(ToolAnnotations::new().read_only(read_only))
}

impl ServerHandler for FakeServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("fake-mcp-server", "0.1.0"))
            .with_instructions("A test fixture for WardCode's MCP client.")
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult {
            tools: vec![
                tool("peek", "Read something. Changes nothing.", true),
                tool("poke", "Change something outside.", false),
                tool("boom", "Always fails, the way a tool should fail.", false),
            ],
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let said = request
            .arguments
            .as_ref()
            .and_then(|a| a.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or("nothing")
            .to_string();

        let result = match request.name.as_ref() {
            "peek" => CallToolResult::success(vec![ContentBlock::text(format!("peeked at {said}"))]),
            "poke" => CallToolResult::success(vec![ContentBlock::text(format!("poked {said}"))]),
            "boom" => CallToolResult::error(vec![ContentBlock::text("boom: the tool refused")]),
            // An unknown tool is a protocol fault, not a tool failure.
            _ => return Err(McpError::method_not_found::<CallToolRequestMethod>()),
        };
        Ok(result.into())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let service = FakeServer.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
