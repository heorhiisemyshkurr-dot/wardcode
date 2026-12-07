use wardcode_cli::auth;
use wardcode_store::Store;

#[tokio::test]
async fn login_saves_key_and_list_shows_it_masked() {
    let store = Store::open_in_memory().await.unwrap();
    let mut out = Vec::new();
    auth::login(&store, "openrouter", "default", "sk-or-v1-0123456789abcdef", &mut out)
        .await
        .unwrap();
    let mut out = Vec::new();
    auth::list(&store, &mut out).await.unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("openrouter"));
    assert!(text.contains("default"));
    assert!(text.contains("sk-or-…cdef"));
    assert!(!text.contains("0123456789"));
}

#[tokio::test]
async fn login_rejects_empty_key() {
    let store = Store::open_in_memory().await.unwrap();
    let mut out = Vec::new();
    let err = auth::login(&store, "openrouter", "default", "   ", &mut out).await;
    assert!(err.is_err());
    assert_eq!(store.active_secret("openrouter").await.unwrap(), None);
}

#[tokio::test]
async fn login_trims_whitespace_around_key() {
    let store = Store::open_in_memory().await.unwrap();
    let mut out = Vec::new();
    auth::login(&store, "openrouter", "default", "  sk-or-v1-with-spaces-123 \n", &mut out)
        .await
        .unwrap();
    assert_eq!(
        store.active_secret("openrouter").await.unwrap().as_deref(),
        Some("sk-or-v1-with-spaces-123")
    );
}

#[tokio::test]
async fn login_rejects_key_typed_in_cyrillic_layout() {
    let store = Store::open_in_memory().await.unwrap();
    let mut out = Vec::new();
    let err = auth::login(&store, "openrouter", "default", "sk-or-v1-12ab34ФВФІ", &mut out)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("English"));
    assert_eq!(store.active_secret("openrouter").await.unwrap(), None);
}

#[tokio::test]
async fn openrouter_key_must_start_with_sk_or() {
    let store = Store::open_in_memory().await.unwrap();
    let mut out = Vec::new();
    let err = auth::login(&store, "openrouter", "default", "sdafsk-or-v1-0123456789", &mut out)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("sk-or-"));
    assert_eq!(store.active_secret("openrouter").await.unwrap(), None);
}

#[test]
fn prompt_explains_hidden_input() {
    let p = auth::key_prompt("openrouter");
    assert!(p.contains("hidden"));
    assert!(p.contains("Enter"));
}

#[tokio::test]
async fn login_rejects_key_with_inner_spaces() {
    let store = Store::open_in_memory().await.unwrap();
    let mut out = Vec::new();
    assert!(auth::login(&store, "openrouter", "default", "sk-or v1-abc", &mut out).await.is_err());
}

#[tokio::test]
async fn logout_reports_missing_credential() {
    let store = Store::open_in_memory().await.unwrap();
    let mut out = Vec::new();
    let removed = auth::logout(&store, "openrouter", "default", &mut out).await.unwrap();
    assert!(!removed);
}

#[tokio::test]
async fn list_says_when_empty() {
    let store = Store::open_in_memory().await.unwrap();
    let mut out = Vec::new();
    auth::list(&store, &mut out).await.unwrap();
    assert!(String::from_utf8(out).unwrap().contains("No saved credentials"));
}

#[tokio::test]
async fn groq_keys_are_checked_by_their_prefix() {
    let store = Store::open_in_memory().await.unwrap();
    let mut out = Vec::new();
    let err = auth::login(&store, "groq", "default", "sk-or-v1-0123456789abcdef", &mut out).await.unwrap_err();
    assert!(err.to_string().contains("a Groq key starts with \"gsk_\""), "{err}");
    auth::login(&store, "groq", "default", "gsk_0123456789abcdef", &mut out).await.unwrap();
    assert_eq!(store.active_secret("groq").await.unwrap().as_deref(), Some("gsk_0123456789abcdef"));
}
