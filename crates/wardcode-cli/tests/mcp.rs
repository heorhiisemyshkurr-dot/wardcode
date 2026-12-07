//! `wardcode mcp …`: setting up external servers and deciding who may use them.

use wardcode_cli::mcp;
use wardcode_sandbox::Role;
use wardcode_store::Store;

/// Run a command and return what it printed.
macro_rules! say {
    ($call:expr) => {{
        let mut out: Vec<u8> = Vec::new();
        let result = $call(&mut out).await;
        result.map(|_| String::from_utf8(out).unwrap())
    }};
}

async fn store_with_github() -> Store {
    let store = Store::open_in_memory().await.unwrap();
    say!(|o| mcp::add(&store, "github", "gh-mcp", vec!["--stdio".into()], None, None, o)).unwrap();
    store
}

#[tokio::test]
async fn a_server_just_added_reaches_nobody() {
    let store = Store::open_in_memory().await.unwrap();
    let said = say!(|o| mcp::add(&store, "github", "gh-mcp", vec![], None, None, o)).unwrap();

    assert!(said.contains("Added MCP server"), "{said}");
    assert!(said.contains("No agent can use it yet"), "it says so plainly: {said}");

    let row = store.mcp_server("github").await.unwrap().unwrap();
    assert!(row.roles.is_empty());
    assert!(!row.write_ok, "and it cannot change anything outside");
    assert!(row.enabled);
}

#[tokio::test]
async fn a_name_that_would_break_tool_names_is_refused() {
    let store = Store::open_in_memory().await.unwrap();
    for bad in ["git__hub", "my server", ""] {
        let result = say!(|o| mcp::add(&store, bad, "cmd", vec![], None, None, o));
        assert!(result.is_err(), "{bad:?} should be refused");
    }
    assert!(store.mcp_servers().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_server_needs_something_to_run() {
    let store = Store::open_in_memory().await.unwrap();
    let result = say!(|o| mcp::add(&store, "github", "   ", vec![], None, None, o));
    assert!(result.is_err());
}

#[tokio::test]
async fn the_key_is_stored_apart_and_never_printed_whole() {
    let store = Store::open_in_memory().await.unwrap();
    let secret = "ghp_abcdefghijklmnopqrstuvwxyz";
    say!(|o| mcp::add(&store, "github", "gh-mcp", vec![], Some("GITHUB_TOKEN".into()), Some(secret), o)).unwrap();

    // Usable for the call…
    assert_eq!(store.active_secret("mcp:github").await.unwrap().as_deref(), Some(secret));
    // …but never shown.
    let shown = say!(|o| mcp::list(&store, o)).unwrap();
    assert!(!shown.contains(secret), "the key leaked into the listing: {shown}");
    assert!(shown.contains("GITHUB_TOKEN"), "the variable is named though: {shown}");
    assert!(shown.contains("ghp_ab"), "the masked form is shown: {shown}");
}

#[tokio::test]
async fn a_server_that_wants_a_key_but_has_none_says_so() {
    let store = Store::open_in_memory().await.unwrap();
    let said =
        say!(|o| mcp::add(&store, "github", "gh-mcp", vec![], Some("GITHUB_TOKEN".into()), None, o)).unwrap();
    assert!(said.contains("It expects a key"), "{said}");
}

#[tokio::test]
async fn roles_are_read_from_a_list_or_from_all() {
    assert_eq!(mcp::parse_roles("worker").unwrap(), [Role::Worker]);
    assert_eq!(mcp::parse_roles(" boss , worker ").unwrap(), [Role::Boss, Role::Worker]);
    assert_eq!(mcp::parse_roles("worker,worker").unwrap(), [Role::Worker], "said twice, counted once");
    assert_eq!(mcp::parse_roles("ALL").unwrap(), Role::ALL.to_vec());

    for bad in ["", " , ", "manager", "boss,manager"] {
        assert!(mcp::parse_roles(bad).is_err(), "{bad:?} should be refused");
    }
}

#[tokio::test]
async fn granting_replaces_what_was_granted_before() {
    let store = store_with_github().await;

    let said = say!(|o| mcp::grant(&store, "github", &[Role::Boss, Role::Worker], o)).unwrap();
    assert!(said.contains("boss, worker"), "{said}");
    assert_eq!(store.mcp_server("github").await.unwrap().unwrap().roles, ["boss", "worker"]);

    // Not added to: replaced, so what is printed is the whole truth.
    let said = say!(|o| mcp::grant(&store, "github", &[Role::Security], o)).unwrap();
    assert!(said.contains("security"), "{said}");
    assert_eq!(store.mcp_server("github").await.unwrap().unwrap().roles, ["security"]);
}

#[tokio::test]
async fn revoking_takes_it_from_one_role_and_leaves_the_rest() {
    let store = store_with_github().await;
    say!(|o| mcp::grant(&store, "github", &Role::ALL, o)).unwrap();

    say!(|o| mcp::revoke(&store, "github", &[Role::Boss], o)).unwrap();
    assert_eq!(store.mcp_server("github").await.unwrap().unwrap().roles, ["worker", "security"]);

    let said = say!(|o| mcp::revoke(&store, "github", &[Role::Worker, Role::Security], o)).unwrap();
    assert!(said.contains("nobody"), "{said}");
    assert!(store.mcp_server("github").await.unwrap().unwrap().roles.is_empty());
}

#[tokio::test]
async fn allowing_writes_says_what_that_means() {
    let store = store_with_github().await;

    let said = say!(|o| mcp::set_write(&store, "github", true, o)).unwrap();
    assert!(said.contains("may now change things outside"), "{said}");
    assert!(said.contains("wardcode mcp log"), "it says where the record goes: {said}");
    assert!(said.contains("Security still only reads"), "and names the one exception: {said}");
    assert!(store.mcp_server("github").await.unwrap().unwrap().write_ok);

    let said = say!(|o| mcp::set_write(&store, "github", false, o)).unwrap();
    assert!(said.contains("read-only"), "{said}");
    assert!(!store.mcp_server("github").await.unwrap().unwrap().write_ok);
}

#[tokio::test]
async fn granting_security_on_a_writing_server_warns_that_it_still_only_reads() {
    let store = store_with_github().await;
    say!(|o| mcp::set_write(&store, "github", true, o)).unwrap();

    let said = say!(|o| mcp::grant(&store, "github", &[Role::Security], o)).unwrap();
    assert!(said.contains("never change anything outside"), "{said}");
}

#[tokio::test]
async fn turning_a_server_off_keeps_how_it_was_set_up() {
    let store = store_with_github().await;
    say!(|o| mcp::grant(&store, "github", &[Role::Worker], o)).unwrap();

    let said = say!(|o| mcp::set_enabled(&store, "github", false, o)).unwrap();
    assert!(said.contains("reach no agent"), "{said}");

    let row = store.mcp_server("github").await.unwrap().unwrap();
    assert!(!row.enabled);
    assert_eq!(row.roles, ["worker"], "the grant survived being turned off");

    let shown = say!(|o| mcp::list(&store, o)).unwrap();
    assert!(shown.contains("turned off"), "{shown}");
}

#[tokio::test]
async fn removing_a_server_takes_its_key_with_it() {
    let store = Store::open_in_memory().await.unwrap();
    say!(|o| mcp::add(&store, "github", "gh-mcp", vec![], Some("T".into()), Some("ghp_abcdefghijkl"), o)).unwrap();

    let said = say!(|o| mcp::remove(&store, "github", o)).unwrap();
    assert!(said.contains("Removed MCP server"), "{said}");
    assert!(said.contains("key was deleted too"), "{said}");
    assert!(store.mcp_server("github").await.unwrap().is_none());
    assert_eq!(store.active_secret("mcp:github").await.unwrap(), None, "the key did not outlive the server");
}

#[tokio::test]
async fn acting_on_a_server_that_is_not_there_says_which_one() {
    let store = Store::open_in_memory().await.unwrap();
    for result in [
        say!(|o| mcp::grant(&store, "ghost", &[Role::Boss], o)),
        say!(|o| mcp::revoke(&store, "ghost", &[Role::Boss], o)),
        say!(|o| mcp::set_write(&store, "ghost", true, o)),
        say!(|o| mcp::set_enabled(&store, "ghost", true, o)),
        say!(|o| mcp::remove(&store, "ghost", o)),
    ] {
        let message = result.unwrap_err().to_string();
        assert!(message.contains("ghost"), "the message names it: {message}");
    }
}

#[tokio::test]
async fn an_empty_setup_tells_the_owner_what_to_type() {
    let store = Store::open_in_memory().await.unwrap();
    let shown = say!(|o| mcp::list(&store, o)).unwrap();
    assert!(shown.contains("wardcode mcp add"), "{shown}");

    let shown = say!(|o| mcp::log(&store, o)).unwrap();
    assert!(shown.contains("No projects yet"), "{shown}");
}

#[tokio::test]
async fn the_log_shows_what_was_called_and_what_failed() {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    store
        .log_mcp_call(&project, &wardcode_store::NewMcpCall {
            server: "github",
            tool: "create_issue",
            role: "worker",
            arguments: r#"{"title":"Crash"}"#,
            ok: true,
            result: "issue #42",
        })
        .await
        .unwrap();
    store
        .log_mcp_call(&project, &wardcode_store::NewMcpCall {
            server: "github",
            tool: "create_issue",
            role: "boss",
            arguments: "{}",
            ok: false,
            result: "refused: no title",
        })
        .await
        .unwrap();

    let shown = say!(|o| mcp::log(&store, o)).unwrap();
    assert!(shown.contains("github__create_issue"), "{shown}");
    assert!(shown.contains("worker") && shown.contains("boss"), "who called shows: {shown}");
    assert!(shown.contains("issue #42"), "{shown}");
    assert!(shown.contains("refused: no title"), "a refusal is in the record too: {shown}");
}

#[tokio::test]
async fn a_run_only_starts_servers_that_are_on_and_granted() {
    let store = Store::open_in_memory().await.unwrap();
    // None of these could ever start: the program does not exist. So any of them
    // being tried would show up as a problem, and none being tried shows as silence.
    for name in ["ungranted", "switched-off", "wanted"] {
        say!(|o| mcp::add(&store, name, "wardcode-no-such-program", vec![], None, None, o)).unwrap();
    }
    say!(|o| mcp::grant(&store, "switched-off", &[Role::Worker], o)).unwrap();
    say!(|o| mcp::set_enabled(&store, "switched-off", false, o)).unwrap();
    say!(|o| mcp::grant(&store, "wanted", &[Role::Worker], o)).unwrap();

    let (hub, problems) = wardcode_core::mcp::connect_all(&store).await;
    assert_eq!(problems.len(), 1, "only the one that was on and granted was tried: {problems:?}");
    assert!(problems[0].contains("wanted"), "{problems:?}");
    assert!(hub.all_tools().is_empty(), "nothing connected, so nothing is offered");
}
