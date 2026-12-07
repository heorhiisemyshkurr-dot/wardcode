//! Which API key to use: a saved account wins over an environment variable,
//! like OpenCode (D-008).

use anyhow::{Result, bail};
use wardcode_store::Store;

/// The key for `provider`, if there is one: the active saved one, else `env_value`.
pub async fn find_key(store: &Store, provider: &str, env_value: Option<String>) -> Result<Option<String>> {
    if let Some(saved) = store.active_secret(provider).await? {
        return Ok(Some(saved));
    }
    Ok(env_value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
}

/// Like [`find_key`], but a missing key is an error that says how to add one.
pub async fn resolve_key(store: &Store, provider: &str, env_value: Option<String>) -> Result<String> {
    match find_key(store, provider, env_value).await? {
        Some(k) => Ok(k),
        None => bail!(crate::i18n::trf(
            "no {provider} API key. Run: wardcode auth login {provider} (or /connect inside wardcode)",
            &[("provider", provider)]
        )),
    }
}
