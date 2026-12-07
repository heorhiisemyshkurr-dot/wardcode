//! The MCP client against a real server over stdio.
//!
//! These tests spawn `fake-mcp-server` as a child process and hold an actual
//! protocol conversation with it — the handshake, `tools/list` and `tools/call`.
//! Nothing here is mocked, because the part worth testing is exactly the part a
//! mock would invent.

use wardcode_mcp::{McpHub, McpServerConfig};
use wardcode_sandbox::Role;

fn server(name: &str) -> McpServerConfig {
    McpServerConfig::new(name, env!("CARGO_BIN_EXE_fake-mcp-server"), vec![])
}

async fn hub_with(roles: Vec<Role>, write_ok: bool) -> McpHub {
    let mut config = server("fake");
    config.roles = roles;
    config.write_ok = write_ok;
    let mut hub = McpHub::new();
    let added = hub.add(config, None).await.expect("the fixture server should connect");
    assert_eq!(added, 3, "the fixture offers peek, poke and boom");
    hub
}

#[tokio::test]
async fn connects_and_reads_the_tool_list() {
    let hub = hub_with(vec![Role::Worker], true).await;
    assert!(hub.is_connected("fake"));

    let mut names: Vec<&str> = hub.all_tools().iter().map(|t| t.full_name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["mcp__fake__boom", "mcp__fake__peek", "mcp__fake__poke"]);

    let peek = hub.all_tools().iter().find(|t| t.tool == "peek").unwrap();
    assert!(peek.read_only, "the fixture marks peek readOnlyHint: true");
    assert_eq!(peek.def.description, "Read something. Changes nothing.");
    assert_eq!(peek.def.parameters["type"], "object");

    let poke = hub.all_tools().iter().find(|t| t.tool == "poke").unwrap();
    assert!(!poke.read_only);
}

#[tokio::test]
async fn an_ungranted_role_sees_nothing_and_cannot_call() {
    let hub = hub_with(vec![Role::Worker], true).await;

    assert!(hub.tools_for(Role::Boss).is_empty(), "Boss was not granted this server");
    let err = hub
        .call(Role::Boss, "mcp__fake__peek", serde_json::json!({}))
        .await
        .expect_err("an ungranted role must not reach the tool");
    assert!(err.contains("not available to boss"), "{err}");
}

#[tokio::test]
async fn a_granted_role_calls_a_tool_for_real() {
    let hub = hub_with(vec![Role::Worker], true).await;

    let out = hub
        .call(Role::Worker, "mcp__fake__peek", serde_json::json!({"text": "the logs"}))
        .await
        .expect("peek should succeed");
    assert_eq!(out, "peeked at the logs");

    let out = hub
        .call(Role::Worker, "mcp__fake__poke", serde_json::json!({"text": "the issue"}))
        .await
        .expect("poke should succeed for a role granted writes");
    assert_eq!(out, "poked the issue");
}

#[tokio::test]
async fn a_failing_tool_is_an_error_for_the_model_not_a_dead_run() {
    let hub = hub_with(vec![Role::Worker], true).await;

    let err = hub
        .call(Role::Worker, "mcp__fake__boom", serde_json::json!({}))
        .await
        .expect_err("boom answers isError: true");
    assert_eq!(err, "boom: the tool refused");

    // The run goes on: the server is still connected and still usable.
    assert!(hub.is_connected("fake"));
    let out = hub.call(Role::Worker, "mcp__fake__peek", serde_json::json!({})).await.unwrap();
    assert_eq!(out, "peeked at nothing");
}

#[tokio::test]
async fn without_write_permission_only_read_only_tools_appear() {
    let hub = hub_with(vec![Role::Worker], false).await;

    let names: Vec<String> = hub.tools_for(Role::Worker).into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["mcp__fake__peek"], "poke and boom change things");

    let err = hub
        .call(Role::Worker, "mcp__fake__poke", serde_json::json!({}))
        .await
        .expect_err("a write tool must not be reachable when writes are off");
    assert!(err.contains("not available to worker"), "{err}");
}

#[tokio::test]
async fn security_stays_read_only_even_with_writes_allowed() {
    let hub = hub_with(Role::ALL.to_vec(), true).await;

    assert_eq!(hub.tools_for(Role::Worker).len(), 3, "Worker gets everything");
    assert_eq!(hub.tools_for(Role::Boss).len(), 3, "Boss gets everything");

    let names: Vec<String> = hub.tools_for(Role::Security).into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["mcp__fake__peek"], "Security never writes outside");

    let err = hub
        .call(Role::Security, "mcp__fake__poke", serde_json::json!({}))
        .await
        .expect_err("Security must not reach a write tool");
    assert!(err.contains("not available to security"), "{err}");

    // Reading is fine for Security.
    let out = hub.call(Role::Security, "mcp__fake__peek", serde_json::json!({})).await.unwrap();
    assert_eq!(out, "peeked at nothing");
}

#[tokio::test]
async fn a_server_that_will_not_start_is_reported_not_fatal() {
    let mut hub = McpHub::new();
    let mut config = McpServerConfig::new("missing", "wardcode-no-such-program-exists", vec![]);
    config.roles = vec![Role::Worker];

    let err = hub.add(config, None).await.expect_err("there is no such program");
    assert!(err.contains("missing"), "the message should name the server: {err}");
    assert!(!hub.is_connected("missing"));

    // The hub is still usable afterwards: one bad server does not poison the rest.
    let mut good = server("fake");
    good.roles = vec![Role::Worker];
    assert_eq!(hub.add(good, None).await.unwrap(), 3);
}

#[tokio::test]
async fn a_removed_server_takes_its_tools_with_it() {
    let mut hub = hub_with(vec![Role::Worker], true).await;
    assert_eq!(hub.tools_for(Role::Worker).len(), 3);

    hub.remove("fake");

    assert!(!hub.is_connected("fake"));
    assert!(hub.tools_for(Role::Worker).is_empty());
    assert!(hub.all_tools().is_empty());
    let err = hub.call(Role::Worker, "mcp__fake__peek", serde_json::json!({})).await.expect_err("gone");
    assert!(err.contains("not available"), "{err}");
}

#[tokio::test]
async fn the_same_server_is_not_connected_twice() {
    let mut hub = hub_with(vec![Role::Worker], true).await;
    let err = hub.add(server("fake"), None).await.expect_err("already there");
    assert!(err.contains("already connected"), "{err}");
    assert_eq!(hub.all_tools().len(), 3, "the second attempt added nothing");
}
