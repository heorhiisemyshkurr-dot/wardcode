use wardcode_cli::run::model_id;

#[test]
fn openrouter_models_are_accepted() {
    assert_eq!(model_id("openrouter/a/b:free").unwrap(), "a/b:free");
}

#[test]
fn groq_models_are_accepted_and_unknown_providers_are_not() {
    assert_eq!(model_id("groq/llama-3.3-70b-versatile").unwrap(), "groq:llama-3.3-70b-versatile");
    let err = model_id("anthropic/claude").unwrap_err();
    assert!(err.to_string().contains("known: openrouter, groq"), "{err}");
}

#[test]
fn malformed_model_is_rejected() {
    assert!(model_id("no-provider").is_err());
}

#[test]
fn live_screen_only_in_a_terminal_without_no_color() {
    use wardcode_cli::run::interactive;
    assert!(interactive(true, true, None));
    assert!(interactive(true, true, Some(String::new())));
    assert!(!interactive(true, true, Some("1".into())));
    assert!(!interactive(false, true, None));
    assert!(!interactive(true, false, None));
}

#[test]
fn model_comes_from_flag_then_saved_then_default() {
    use wardcode_cli::run::{DEFAULT_MODEL, pick_model};
    assert_eq!(pick_model(Some("openrouter/a".into()), Some("openrouter/b".into())), "openrouter/a");
    assert_eq!(pick_model(None, Some("openrouter/b".into())), "openrouter/b");
    assert_eq!(pick_model(None, None), DEFAULT_MODEL);
    assert_eq!(DEFAULT_MODEL, "openrouter/openrouter/free");
}

#[test]
fn project_folder_is_the_current_one() {
    use wardcode_cli::run::project_dir;
    use std::path::Path;
    let d = project_dir(Path::new(r"C:\work\calc"), Some(Path::new(r"C:\Users\me")), "calc", |_| false);
    assert_eq!(d, Path::new(r"C:\work\calc"));
}

#[test]
fn the_home_folder_gets_a_new_project_folder() {
    use wardcode_cli::run::project_dir;
    use std::path::Path;
    let home = Path::new(r"C:\Users\me");
    let d = project_dir(home, Some(home), "Hello world in Python", |_| false);
    assert_eq!(d, home.join("wardcode-projects").join("hello-world-in-python-1"));
}

// A root has no parent, which is what needs_own_folder reads. But which string is a root
// depends on the system running the test, not on the system the path was written for: to
// Linux, `C:\` is an ordinary relative name and it has a parent. So each system checks its
// own root and the behaviour stays covered on both.
#[test]
fn a_root_gets_a_new_project_folder() {
    use wardcode_cli::run::project_dir;
    use std::path::Path;
    let home = Path::new(if cfg!(windows) { r"C:\Users\me" } else { "/home/me" });
    let root = Path::new(if cfg!(windows) { r"C:\" } else { "/" });
    assert!(root.parent().is_none(), "{root:?} has to be a root on this system");
    let taken = home.join("wardcode-projects").join("hello-world-in-python-1");
    let d = project_dir(root, Some(home), "Hello world in Python", |p| p == taken);
    assert_eq!(d, home.join("wardcode-projects").join("hello-world-in-python-2"));
}

#[test]
fn routing_is_off_until_a_routing_model_is_chosen() {
    use wardcode_cli::run::routing_from;
    use wardcode_sandbox::Role;
    assert_eq!(routing_from(None, Some("  "), "base:free", vec![]).unwrap(), None);
    let r = routing_from(Some("openrouter/google/gemma-4-31b-it:free"), None, "base:free", vec![Role::Worker]).unwrap().unwrap();
    assert_eq!(r.strong, "google/gemma-4-31b-it:free");
    assert_eq!(r.fast, "base:free", "the unset one is the common model");
    assert_eq!(r.pinned, [Role::Worker]);
    assert!(routing_from(Some("gemma"), None, "base:free", vec![]).is_err());
}

#[tokio::test]
async fn backups_are_the_automatic_models_of_the_other_providers() {
    use wardcode_cli::run::{auto_model_key, backup_models};
    let store = wardcode_store::Store::open_in_memory().await.unwrap();
    store.set_setting(&auto_model_key("groq"), "groq/openai/gpt-oss-120b groq/openai/gpt-oss-20b").await.unwrap();
    store.set_setting(&auto_model_key("openrouter"), "openrouter/openrouter/free openrouter/openrouter/free").await.unwrap();
    let keys = vec![("openrouter".to_string(), "sk-or-1".to_string()), ("groq".to_string(), "gsk_1".to_string())];
    // Working on OpenRouter: Groq is the backup.
    assert_eq!(backup_models(&store, &keys, "openrouter/openrouter/free").await.unwrap(), ["groq:openai/gpt-oss-120b"]);
    // Working on Groq: OpenRouter is the backup.
    assert_eq!(backup_models(&store, &keys, "groq/openai/gpt-oss-120b").await.unwrap(), ["openrouter/free"]);
    // A provider without a key is no backup.
    assert!(backup_models(&store, &keys[..1], "openrouter/openrouter/free").await.unwrap().is_empty());
}

#[tokio::test]
async fn an_openrouter_key_without_an_automatic_choice_still_backs_up() {
    use wardcode_cli::run::backup_models;
    let store = wardcode_store::Store::open_in_memory().await.unwrap();
    let keys = vec![("groq".to_string(), "gsk_1".to_string()), ("openrouter".to_string(), "sk-or-1".to_string())];
    assert_eq!(backup_models(&store, &keys, "groq/openai/gpt-oss-120b").await.unwrap(), ["openrouter/free"]);
}

#[tokio::test]
async fn a_detected_small_model_does_not_turn_routing_on_by_itself() {
    use wardcode_cli::run::{RunArgs, auto_model_key, load_routing};
    // Tried and withdrawn (D-079). Sending easy tasks to the provider's own small
    // model made a run three times faster and stopped it finishing: two runs of the
    // same project, both stuck, 0 of 2 tasks accepted, where the owner's own model
    // had carried that project to the end twice. Whoever thinks of this again: the
    // measurements are in the project history, not in this repository.
    let store = wardcode_store::Store::open_in_memory().await.unwrap();
    store
        .set_setting(&auto_model_key("nvidia"), "nvidia/nvidia/nemotron-super-120b nvidia/nvidia/nemotron-lightning-30b")
        .await
        .unwrap();
    let args = RunArgs::default();
    assert_eq!(
        load_routing(&store, "nvidia/z-ai/glm-5.3-flash", &args).await.unwrap(),
        None,
        "a detected pair is for backup, not for quietly handing work to a weaker model"
    );

    // Chosen by hand, it is used: the owner may still decide this for themselves.
    store.set_setting(wardcode_cli::run::FAST_SETTING, "nvidia/nvidia/nemotron-lightning-30b").await.unwrap();
    let r = load_routing(&store, "nvidia/z-ai/glm-5.3-flash", &args).await.unwrap().unwrap();
    assert_eq!(r.strong, "nvidia:z-ai/glm-5.3-flash");
    assert_eq!(r.fast, "nvidia:nvidia/nemotron-lightning-30b");
}
