use wardcode_core::adapters::{GitCommitter, load_limits, project_slug, save_limit};
use wardcode_core::{Committer, Limits};
use wardcode_store::Store;

#[tokio::test]
async fn limits_default_when_nothing_saved() {
    let store = Store::open_in_memory().await.unwrap();
    assert_eq!(load_limits(&store).await.unwrap(), Limits::default());
}

#[tokio::test]
async fn saved_limits_are_loaded() {
    let store = Store::open_in_memory().await.unwrap();
    save_limit(&store, "max_rounds", "7").await.unwrap();
    save_limit(&store, "budget_usd", "2.5").await.unwrap();
    save_limit(&store, "max_turns", "50").await.unwrap();
    let l = load_limits(&store).await.unwrap();
    assert_eq!(l.max_rounds, 7);
    assert_eq!(l.budget_usd, 2.5);
    assert_eq!(l.max_turns, 50);
}

#[tokio::test]
async fn invalid_limit_values_are_rejected() {
    let store = Store::open_in_memory().await.unwrap();
    assert!(save_limit(&store, "max_rounds", "zero").await.is_err());
    assert!(save_limit(&store, "max_rounds", "0").await.is_err());
    assert!(save_limit(&store, "budget_usd", "-1").await.is_err());
    assert!(save_limit(&store, "unknown_key", "1").await.is_err());
}

#[test]
fn slug_is_safe_for_docker_names() {
    assert_eq!(project_slug("My Cool App!", "p123"), "my-cool-app-p123");
    assert_eq!(project_slug("Привет", "p1"), "project-p1");
}

#[tokio::test]
async fn git_committer_commits_with_coauthor() {
    let dir = tempfile::tempdir().unwrap();
    let c = GitCommitter::init(dir.path(), wardcode_git::DEFAULT_COAUTHOR).await.unwrap();
    for args in [["config", "user.name", "T"], ["config", "user.email", "t@example.com"]] {
        std::process::Command::new("git").args(args).current_dir(dir.path()).output().unwrap();
    }
    std::fs::write(dir.path().join("a.txt"), "x").unwrap();
    let hash = c.commit("Task 1: A").await.unwrap();
    assert!(hash.is_some());
}

async fn session_with_repo() -> (tempfile::TempDir, Store, wardcode_store::SessionInfo) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().await.unwrap();
    let path = dir.path().to_string_lossy().to_string();
    let id = store.create_project("demo", &path, "standard").await.unwrap();
    GitCommitter::init(dir.path(), wardcode_git::DEFAULT_COAUTHOR).await.unwrap();
    for args in [["config", "user.name", "T"], ["config", "user.email", "t@example.com"]] {
        std::process::Command::new("git").args(args).current_dir(dir.path()).output().unwrap();
    }
    let session = store.sessions(None).await.unwrap().into_iter().find(|s| s.id == id).unwrap();
    (dir, store, session)
}

#[tokio::test]
async fn undo_reverts_the_last_task_and_reopens_it() {
    use wardcode_core::adapters::undo_last_commit;
    let (dir, store, session) = session_with_repo().await;
    let task = store.insert_task(&session.id, "Hello", "d").await.unwrap();
    store.update_task(task, "accepted", 2).await.unwrap();
    let c = GitCommitter::init(dir.path(), wardcode_git::DEFAULT_COAUTHOR).await.unwrap();
    std::fs::write(dir.path().join("a.txt"), "x").unwrap();
    c.commit(&format!("Task {task}: Hello")).await.unwrap();

    let line = undo_last_commit(&store, &session, wardcode_git::DEFAULT_COAUTHOR).await.unwrap();
    assert!(line.contains(&format!("Task #{task} is open again")), "{line}");
    assert!(!dir.path().join("a.txt").exists(), "the change is reverted");
    let t = &store.tasks(&session.id).await.unwrap()[0];
    assert_eq!((t.status.as_str(), t.rounds), ("pending", 2));
}

#[tokio::test]
async fn undo_leaves_commits_not_made_by_wardcode() {
    use wardcode_core::adapters::undo_last_commit;
    let (dir, store, session) = session_with_repo().await;
    std::fs::write(dir.path().join("mine.txt"), "x").unwrap();
    for args in [&["add", "-A"][..], &["commit", "-q", "-m", "my own work"][..]] {
        std::process::Command::new("git").args(args).current_dir(dir.path()).output().unwrap();
    }
    let err = undo_last_commit(&store, &session, wardcode_git::DEFAULT_COAUTHOR).await.unwrap_err();
    assert!(err.contains("not made by WardCode"), "{err}");
    assert!(dir.path().join("mine.txt").exists());
}

#[tokio::test]
async fn undo_without_commits_explains_why() {
    use wardcode_core::adapters::undo_last_commit;
    let (_dir, store, session) = session_with_repo().await;
    let err = undo_last_commit(&store, &session, wardcode_git::DEFAULT_COAUTHOR).await.unwrap_err();
    assert!(err.contains("no commits"), "{err}");
}

#[tokio::test]
async fn tests_need_a_test_command() {
    use wardcode_core::adapters::run_project_tests;
    let (_dir, store, session) = session_with_repo().await;
    let err = run_project_tests(&store, &session).await.unwrap_err();
    assert!(err.contains("no test command"), "{err}");
}

#[test]
fn tests_are_detected_from_project_files() {
    use wardcode_core::adapters::detect_tests;
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(detect_tests(dir.path()), None);
    std::fs::write(dir.path().join("requirements.txt"), "").unwrap();
    assert_eq!(detect_tests(dir.path()), Some(("python", "python -m pytest")));
    std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
    assert_eq!(detect_tests(dir.path()), Some(("rust", "cargo test")));
}

#[test]
fn folder_session_is_stable_and_unsaved() {
    use wardcode_core::adapters::folder_session;
    let dir = tempfile::tempdir().unwrap();
    let a = folder_session(dir.path(), false, 1);
    let b = folder_session(dir.path(), true, 2);
    assert_eq!(a.id, b.id, "the same folder keeps its id (Docker containers are reused)");
    assert!(a.id.starts_with("dir") && a.id.len() == 19);
    assert_eq!((a.mode.as_str(), b.mode.as_str()), ("standard", "maximum"));
    let other = tempfile::tempdir().unwrap();
    assert_ne!(folder_session(other.path(), false, 1).id, a.id);
}

#[tokio::test]
async fn folder_without_session_can_undo_a_wardcode_commit() {
    use wardcode_core::adapters::{folder_session, undo_last_commit};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().await.unwrap();
    let coauthor = wardcode_git::DEFAULT_COAUTHOR;
    let git = GitCommitter::init(dir.path(), coauthor).await.unwrap();
    for args in [["config", "user.name", "T"], ["config", "user.email", "t@example.com"]] {
        std::process::Command::new("git").args(args).current_dir(dir.path()).output().unwrap();
    }
    std::fs::write(dir.path().join("a.txt"), "1").unwrap();
    git.commit("Task 1: first").await.unwrap();
    let line = undo_last_commit(&store, &folder_session(dir.path(), false, 0), coauthor).await.unwrap();
    assert!(line.starts_with("Undid"), "{line}");
    assert!(!dir.path().join("a.txt").exists());
}

#[test]
fn windows_verbatim_prefix_is_removed() {
    use wardcode_core::adapters::plain_path;
    use std::path::PathBuf;
    assert_eq!(plain_path(PathBuf::from(r"\\?\C:\Users\bob")), PathBuf::from(r"C:\Users\bob"));
    assert_eq!(plain_path(PathBuf::from(r"\\?\UNC\srv\share")), PathBuf::from(r"\\srv\share"));
    assert_eq!(plain_path(PathBuf::from("/home/bob")), PathBuf::from("/home/bob"));
}

#[test]
fn session_path_has_no_verbatim_prefix() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!wardcode_core::adapters::session_path(dir.path()).starts_with(r"\\?\"));
}

#[tokio::test]
async fn fallback_model_defaults_to_the_free_router_and_can_be_changed_or_turned_off() {
    let store = Store::open_in_memory().await.unwrap();
    assert_eq!(load_limits(&store).await.unwrap().fallback_model.as_deref(), Some("openrouter/free"));
    save_limit(&store, "fallback_model", "openrouter/google/gemma-4-31b-it:free").await.unwrap();
    assert_eq!(load_limits(&store).await.unwrap().fallback_model.as_deref(), Some("google/gemma-4-31b-it:free"));
    save_limit(&store, "fallback_model", "OFF").await.unwrap();
    assert_eq!(load_limits(&store).await.unwrap().fallback_model, None);
    assert!(save_limit(&store, "fallback_model", "gemma").await.is_err(), "needs provider/model");
    assert!(save_limit(&store, "fallback_model", "anthropic/claude").await.is_err(), "only OpenRouter for now");
}

// ---------- the fallback may belong to any provider (D-075) ----------

#[test]
fn a_fallback_can_be_a_model_of_any_provider_there_is_a_key_for() {
    use wardcode_core::adapters::parse_fallback;

    // What the owner could not set before: their only key is NVIDIA.
    assert_eq!(
        parse_fallback("nvidia/nvidia/nemotron-3.5-lightning-30b-a3b").unwrap(),
        Some("nvidia:nvidia/nemotron-3.5-lightning-30b-a3b".to_string())
    );
    assert_eq!(parse_fallback("groq/openai/gpt-oss-120b").unwrap(), Some("groq:openai/gpt-oss-120b".to_string()));
}

#[test]
fn the_old_openrouter_fallback_still_means_what_it_meant() {
    use wardcode_core::adapters::parse_fallback;

    // Saved settings must keep working: OpenRouter models carry no prefix.
    assert_eq!(parse_fallback("openrouter/openrouter/free").unwrap(), Some("openrouter/free".to_string()));
    assert_eq!(parse_fallback("off").unwrap(), None);
    assert_eq!(parse_fallback("OFF").unwrap(), None);
}

#[test]
fn an_unknown_provider_is_refused_and_the_known_ones_are_named() {
    use wardcode_core::adapters::parse_fallback;

    let message = parse_fallback("nosuch/model").unwrap_err();
    assert!(message.contains("nvidia"), "it says what can be used: {message}");
    assert!(parse_fallback("just-a-name").is_err(), "a model without a provider is not enough");
}
