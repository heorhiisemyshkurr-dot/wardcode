use wardcode_cli::keys::{find_key, resolve_key};
use wardcode_store::Store;

#[tokio::test]
async fn saved_key_wins_over_environment() {
    let store = Store::open_in_memory().await.unwrap();
    store.save_credential("openrouter", "default", "saved-key-123456").await.unwrap();
    let key = resolve_key(&store, "openrouter", Some("env-key-abcdef".into())).await.unwrap();
    assert_eq!(key, "saved-key-123456");
}

#[tokio::test]
async fn environment_key_used_when_nothing_saved() {
    let store = Store::open_in_memory().await.unwrap();
    let key = resolve_key(&store, "openrouter", Some("env-key-abcdef".into())).await.unwrap();
    assert_eq!(key, "env-key-abcdef");
}

#[tokio::test]
async fn missing_key_is_a_clear_error() {
    let store = Store::open_in_memory().await.unwrap();
    let err = resolve_key(&store, "openrouter", None).await.unwrap_err();
    assert!(err.to_string().contains("wardcode auth login openrouter"));
}

#[tokio::test]
async fn missing_key_is_none_not_an_error() {
    // The live screen must open without a key; the user adds one with /connect.
    let store = Store::open_in_memory().await.unwrap();
    assert_eq!(find_key(&store, "openrouter", None).await.unwrap(), None);
    assert_eq!(find_key(&store, "openrouter", Some("  ".into())).await.unwrap(), None);
}
