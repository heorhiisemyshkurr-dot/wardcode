use wardcode_store::{mask_key, McpServerRow, NewMcpCall, Store};

#[tokio::test]
async fn saves_and_reads_active_credential() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_credential("openrouter", "default", "sk-or-v1-secret-123456").await.unwrap();
    assert_eq!(
        store.active_secret("openrouter").await.unwrap().as_deref(),
        Some("sk-or-v1-secret-123456")
    );
}

#[tokio::test]
async fn newest_credential_becomes_active() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_credential("openrouter", "home", "key-one-aaaaaaaa").await.unwrap();
    store.save_credential("openrouter", "work", "key-two-bbbbbbbb").await.unwrap();
    assert_eq!(store.active_secret("openrouter").await.unwrap().as_deref(), Some("key-two-bbbbbbbb"));
}

#[tokio::test]
async fn saving_same_label_replaces_secret() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_credential("openrouter", "default", "old-key-aaaaaaaa").await.unwrap();
    store.save_credential("openrouter", "default", "new-key-bbbbbbbb").await.unwrap();
    let list = store.list_credentials().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(store.active_secret("openrouter").await.unwrap().as_deref(), Some("new-key-bbbbbbbb"));
}

#[tokio::test]
async fn list_never_exposes_full_secret() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_credential("openrouter", "default", "sk-or-v1-0123456789abcdef").await.unwrap();
    let list = store.list_credentials().await.unwrap();
    assert_eq!(list[0].provider, "openrouter");
    assert_eq!(list[0].label, "default");
    assert!(list[0].active);
    assert!(!list[0].masked.contains("0123456789"));
}

#[tokio::test]
async fn delete_credential_removes_it() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_credential("openrouter", "default", "sk-or-v1-0123456789abcdef").await.unwrap();
    assert!(store.delete_credential("openrouter", "default").await.unwrap());
    assert_eq!(store.active_secret("openrouter").await.unwrap(), None);
    assert!(!store.delete_credential("openrouter", "default").await.unwrap());
}

#[tokio::test]
async fn deleting_active_promotes_newest_remaining() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_credential("openrouter", "home", "key-one-aaaaaaaa").await.unwrap();
    store.save_credential("openrouter", "work", "key-two-bbbbbbbb").await.unwrap();
    store.delete_credential("openrouter", "work").await.unwrap();
    assert_eq!(store.active_secret("openrouter").await.unwrap().as_deref(), Some("key-one-aaaaaaaa"));
}

#[test]
fn mask_key_hides_middle() {
    assert_eq!(mask_key("sk-or-v1-0123456789abcdef"), "sk-or-…cdef");
    assert_eq!(mask_key("short"), "****");
}

#[tokio::test]
async fn file_database_persists_between_opens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("wardcode.db");
    {
        let store = Store::open(&path).await.unwrap();
        store.save_credential("openrouter", "default", "persisted-key-123").await.unwrap();
        store.close().await;
    }
    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.active_secret("openrouter").await.unwrap().as_deref(), Some("persisted-key-123"));
    store.close().await;
}

#[tokio::test]
async fn settings_roundtrip() {
    let store = Store::open_in_memory().await.unwrap();
    assert_eq!(store.get_setting("max_rounds").await.unwrap(), None);
    store.set_setting("max_rounds", "7").await.unwrap();
    store.set_setting("max_rounds", "8").await.unwrap();
    assert_eq!(store.get_setting("max_rounds").await.unwrap().as_deref(), Some("8"));
}

#[tokio::test]
async fn messages_are_stored_in_order() {
    let store = Store::open_in_memory().await.unwrap();
    let p = store.create_project("demo", "/tmp/demo", "standard").await.unwrap();
    store.add_message(&p, "boss", "text", "plan").await.unwrap();
    store.add_message(&p, "worker", "text", "done").await.unwrap();
    let msgs = store.messages(&p).await.unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].author, "boss");
    assert_eq!(msgs[1].content, "done");
}

#[test]
fn default_db_path_respects_env_override() {
    // SAFETY: test-only, single-threaded access to this variable in this test binary.
    unsafe { std::env::set_var("WARDCODE_DB", "C:/custom/x.db") };
    assert_eq!(wardcode_store::default_db_path().unwrap(), std::path::PathBuf::from("C:/custom/x.db"));
    unsafe { std::env::remove_var("WARDCODE_DB") };
}

/// sqlx checksums every migration: a CRLF checkout (Git on Windows) would make an
/// existing database refuse to open ("migration 1 was previously applied but has
/// been modified"). .gitattributes keeps them LF; this test guards it.
#[test]
fn migrations_have_unix_line_endings() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut n = 0;
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "sql") {
            n += 1;
            assert!(!std::fs::read(&p).unwrap().contains(&b'\r'), "{} has CRLF line endings", p.display());
        }
    }
    assert!(n >= 5);
}

#[tokio::test]
async fn keys_saved_under_the_old_name_are_kept() {
    use wardcode_store::db_path_in;
    let base = tempfile::tempdir().unwrap();
    let old = base.path().join("codecrew").join("codecrew.db");
    {
        let store = Store::open(&old).await.unwrap();
        store.save_credential("groq", "default", "gsk_old_key_123456").await.unwrap();
        store.close().await;
    }
    let path = db_path_in(base.path());
    assert_eq!(path, base.path().join("wardcode").join("wardcode.db"));
    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.active_secret("groq").await.unwrap().as_deref(), Some("gsk_old_key_123456"));
    store.close().await;
    assert!(old.exists(), "the old file stays");
    // Once the new one exists, the old one is not copied again.
    std::fs::write(&old, b"changed").unwrap();
    db_path_in(base.path());
    assert!(std::fs::metadata(&path).unwrap().len() > 7);
}

// ---------- external MCP servers (item 9) ----------

fn server(name: &str) -> McpServerRow {
    McpServerRow {
        name: name.into(),
        command: "gh-mcp".into(),
        args: vec!["--stdio".into()],
        secret_env: Some("GITHUB_TOKEN".into()),
        roles: vec![],
        write_ok: false,
        enabled: true,
    }
}

#[tokio::test]
async fn an_mcp_server_is_saved_and_read_back_whole() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_mcp_server(&server("github")).await.unwrap();

    let back = store.mcp_server("github").await.unwrap().expect("just saved");
    assert_eq!(back, server("github"));
    assert_eq!(store.mcp_servers().await.unwrap(), vec![server("github")]);
}

#[tokio::test]
async fn a_new_mcp_server_is_granted_to_nobody() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_mcp_server(&server("github")).await.unwrap();

    let back = store.mcp_server("github").await.unwrap().unwrap();
    assert!(back.roles.is_empty(), "a server just added reaches no role");
    assert!(!back.write_ok, "and may not change anything outside");
}

#[tokio::test]
async fn grants_are_replaced_not_added_to() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_mcp_server(&server("github")).await.unwrap();

    assert!(store.set_mcp_roles("github", &["boss".into(), "worker".into()]).await.unwrap());
    assert_eq!(store.mcp_server("github").await.unwrap().unwrap().roles, ["boss", "worker"]);

    assert!(store.set_mcp_roles("github", &["worker".into()]).await.unwrap());
    assert_eq!(store.mcp_server("github").await.unwrap().unwrap().roles, ["worker"]);

    assert!(store.set_mcp_roles("github", &[]).await.unwrap());
    assert!(store.mcp_server("github").await.unwrap().unwrap().roles.is_empty());
}

#[tokio::test]
async fn writing_and_being_enabled_are_switched_separately() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_mcp_server(&server("github")).await.unwrap();

    assert!(store.set_mcp_write_ok("github", true).await.unwrap());
    assert!(store.set_mcp_enabled("github", false).await.unwrap());

    let back = store.mcp_server("github").await.unwrap().unwrap();
    assert!(back.write_ok);
    assert!(!back.enabled, "turned off but still configured");
}

#[tokio::test]
async fn saving_the_same_name_replaces_the_server() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_mcp_server(&server("github")).await.unwrap();
    store.set_mcp_roles("github", &["boss".into()]).await.unwrap();

    let mut moved = server("github");
    moved.command = "gh-mcp-v2".into();
    moved.roles = vec!["worker".into()];
    store.save_mcp_server(&moved).await.unwrap();

    assert_eq!(store.mcp_servers().await.unwrap().len(), 1, "not a second row");
    let back = store.mcp_server("github").await.unwrap().unwrap();
    assert_eq!(back.command, "gh-mcp-v2");
    assert_eq!(back.roles, ["worker"]);
}

#[tokio::test]
async fn a_deleted_mcp_server_is_gone_and_says_so_once() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_mcp_server(&server("github")).await.unwrap();

    assert!(store.delete_mcp_server("github").await.unwrap());
    assert!(store.mcp_server("github").await.unwrap().is_none());
    assert!(store.mcp_servers().await.unwrap().is_empty());
    assert!(!store.delete_mcp_server("github").await.unwrap(), "nothing left to delete");
}

#[tokio::test]
async fn changing_a_server_that_does_not_exist_reports_it() {
    let store = Store::open_in_memory().await.unwrap();
    assert!(!store.set_mcp_roles("ghost", &["boss".into()]).await.unwrap());
    assert!(!store.set_mcp_write_ok("ghost", true).await.unwrap());
    assert!(!store.set_mcp_enabled("ghost", false).await.unwrap());
}

#[tokio::test]
async fn a_server_without_a_secret_keeps_no_variable() {
    let store = Store::open_in_memory().await.unwrap();
    let mut plain = server("local");
    plain.secret_env = None;
    plain.args = vec![];
    store.save_mcp_server(&plain).await.unwrap();

    let back = store.mcp_server("local").await.unwrap().unwrap();
    assert_eq!(back.secret_env, None);
    assert!(back.args.is_empty());
}

#[tokio::test]
async fn the_secret_itself_lives_with_the_other_keys_and_is_masked() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_mcp_server(&server("github")).await.unwrap();
    store.save_credential("mcp:github", "default", "ghp_abcdefghijklmnop").await.unwrap();

    // Readable for the call, masked for the eye: the same rule as every other key.
    assert_eq!(store.active_secret("mcp:github").await.unwrap().as_deref(), Some("ghp_abcdefghijklmnop"));
    let shown = store.list_credentials().await.unwrap();
    let row = shown.iter().find(|c| c.provider == "mcp:github").unwrap();
    assert_eq!(row.masked, mask_key("ghp_abcdefghijklmnop"));
    assert!(!row.masked.contains("efghijkl"));
}

#[tokio::test]
async fn every_external_call_is_recorded_for_the_owner() {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("p", "/tmp/p", "standard").await.unwrap();

    store
        .log_mcp_call(&project, &NewMcpCall {
            server: "github",
            tool: "create_issue",
            role: "worker",
            arguments: r#"{"title":"Crash on start"}"#,
            ok: true,
            result: "issue #42 created",
        })
        .await
        .unwrap();
    store
        .log_mcp_call(&project, &NewMcpCall {
            server: "github",
            tool: "create_issue",
            role: "boss",
            arguments: "{}",
            ok: false,
            result: "refused: no title",
        })
        .await
        .unwrap();

    let calls = store.mcp_calls(&project).await.unwrap();
    assert_eq!(calls.len(), 2, "both the success and the failure are kept");
    assert_eq!(calls[0].server, "github");
    assert_eq!(calls[0].tool, "create_issue");
    assert_eq!(calls[0].role, "worker");
    assert!(calls[0].ok);
    assert_eq!(calls[0].result, "issue #42 created");
    assert_eq!(calls[1].role, "boss");
    assert!(!calls[1].ok, "a refused call is evidence too");
}

#[tokio::test]
async fn the_trail_is_not_project_memory() {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("p", "/tmp/p", "standard").await.unwrap();

    store
        .log_mcp_call(&project, &NewMcpCall {
            server: "github",
            tool: "peek",
            role: "worker",
            arguments: "{}",
            ok: true,
            result: "read it",
        })
        .await
        .unwrap();

    // Notes go to every agent at the start of a run. The trail must not, or an agent
    // would read its own tracks and the owner's memory would fill with call logs.
    assert!(store.notes(&project).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_long_call_is_cut_and_says_how_much_was_dropped() {
    let store = Store::open_in_memory().await.unwrap();
    let project = store.create_project("p", "/tmp/p", "standard").await.unwrap();
    let huge = "x".repeat(1000);

    store
        .log_mcp_call(&project, &NewMcpCall {
            server: "db",
            tool: "query",
            role: "worker",
            arguments: "{}",
            ok: true,
            result: &huge,
        })
        .await
        .unwrap();

    let call = store.mcp_calls(&project).await.unwrap().pop().unwrap();
    assert!(call.result.len() < huge.len(), "a trail is not a copy of the traffic");
    assert!(call.result.contains("(+600 characters)"), "it says what it dropped: {}", call.result);
}

#[tokio::test]
async fn trails_of_different_projects_do_not_mix() {
    let store = Store::open_in_memory().await.unwrap();
    let one = store.create_project("one", "/tmp/one", "standard").await.unwrap();
    let two = store.create_project("two", "/tmp/two", "standard").await.unwrap();

    let call = NewMcpCall { server: "s", tool: "t", role: "worker", arguments: "{}", ok: true, result: "r" };
    store.log_mcp_call(&one, &call).await.unwrap();

    assert_eq!(store.mcp_calls(&one).await.unwrap().len(), 1);
    assert!(store.mcp_calls(&two).await.unwrap().is_empty());
}
