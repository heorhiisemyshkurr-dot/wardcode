//! `wardcode auth login | list | logout` — the same model as OpenCode (D-017).

use std::io::Write;

use anyhow::{Result, bail};
use wardcode_store::Store;

use crate::i18n::{tr, trf};

/// Prompt for hidden key input.
pub fn key_prompt(provider: &str) -> String {
    format!(
        "{} ",
        trf("{provider} API key (input is hidden: switch the layout to English, paste the key and press Enter):", &[("provider", provider)])
    )
}

/// Save a key for `provider` under `label` and make it active.
pub async fn login(
    store: &Store,
    provider: &str,
    label: &str,
    key: &str,
    out: &mut impl Write,
) -> Result<()> {
    let key = key.trim();
    if key.is_empty() {
        bail!("{}", tr("the key is empty; nothing was saved"));
    }
    if !key.is_ascii() {
        bail!(
            "{}",
            tr("the key contains non-Latin characters, so it was not saved. Switch the keyboard \
                layout to English (Win+Space) and paste the key again")
        );
    }
    if key.chars().any(char::is_whitespace) {
        bail!("{}", tr("the key contains spaces; nothing was saved"));
    }
    if let Some(p) = wardcode_llm::providers::provider(provider)
        && !key.starts_with(p.key_prefix)
    {
        bail!(
            "{}",
            trf(
                "a {provider} key starts with \"{prefix}\"; this one starts with \"{start}\", so it was not \
                 saved. Paste only the key, without typing anything before it",
                &[
                    ("provider", p.name),
                    ("prefix", p.key_prefix),
                    ("start", &key.chars().take(p.key_prefix.len().max(4)).collect::<String>()),
                ],
            )
        );
    }
    store.save_credential(provider, label, key).await?;
    writeln!(
        out,
        "{}",
        trf(
            "Saved {provider} key \"{label}\" ({masked}) and made it active.",
            &[("provider", provider), ("label", label), ("masked", &wardcode_store::mask_key(key))],
        )
    )?;
    Ok(())
}

/// Print all saved credentials, masked.
pub async fn list(store: &Store, out: &mut impl Write) -> Result<()> {
    let creds = store.list_credentials().await?;
    if creds.is_empty() {
        writeln!(out, "{}", tr("No saved credentials. Run: wardcode auth login openrouter"))?;
        return Ok(());
    }
    for c in creds {
        let mark = if c.active { "*" } else { " " };
        writeln!(out, "{mark} {:<12} {:<12} {}", c.provider, c.label, c.masked)?;
    }
    Ok(())
}

/// Remove a saved credential. Returns whether it existed.
pub async fn logout(
    store: &Store,
    provider: &str,
    label: &str,
    out: &mut impl Write,
) -> Result<bool> {
    let removed = store.delete_credential(provider, label).await?;
    if removed {
        writeln!(out, "{}", trf("Removed {provider} key \"{label}\".", &[("provider", provider), ("label", label)]))?;
    } else {
        writeln!(out, "{}", trf("No {provider} key named \"{label}\".", &[("provider", provider), ("label", label)]))?;
    }
    Ok(removed)
}
