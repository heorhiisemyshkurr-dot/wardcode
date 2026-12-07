//! Model catalog from models.dev (D-017), like OpenCode.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::{LlmError, ModelRef};

/// Public catalog URL.
pub const MODELS_DEV_URL: &str = "https://models.dev/api.json";

#[derive(Debug, Clone, Deserialize)]
pub struct Cost {
    #[serde(default)]
    pub input: f64,
    #[serde(default)]
    pub output: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Limit {
    #[serde(default)]
    pub context: u64,
    #[serde(default)]
    pub output: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub tool_call: bool,
    pub cost: Option<Cost>,
    pub limit: Option<Limit>,
    /// "deprecated", "beta", or none for a stable model.
    #[serde(default)]
    pub status: Option<String>,
}

impl ModelInfo {
    /// True when both input and output cost zero.
    pub fn is_free(&self) -> bool {
        self.cost.as_ref().is_some_and(|c| c.input == 0.0 && c.output == 0.0)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub models: BTreeMap<String, ModelInfo>,
}

/// The parsed models.dev catalog.
#[derive(Debug, Clone)]
pub struct Catalog {
    providers: BTreeMap<String, ProviderInfo>,
}

impl Catalog {
    pub fn from_json(text: &str) -> Result<Self, LlmError> {
        let providers: BTreeMap<String, ProviderInfo> =
            serde_json::from_str(text).map_err(|e| LlmError::BadResponse(e.to_string()))?;
        Ok(Self { providers })
    }

    /// Download the catalog.
    pub async fn fetch(url: &str) -> Result<String, LlmError> {
        let resp = reqwest::get(url).await.map_err(|e| LlmError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(LlmError::Provider { status: resp.status().as_u16(), message: url.to_string() });
        }
        resp.text().await.map_err(|e| LlmError::Network(e.to_string()))
    }

    /// Models of a provider that support tool calling (agents need tools),
    /// sorted by id. With `free_only`, only zero-cost models.
    pub fn models(&self, provider: &str, free_only: bool) -> Vec<&ModelInfo> {
        self.providers
            .get(provider)
            .map(|p| {
                p.models
                    .values()
                    .filter(|m| m.tool_call && (!free_only || m.is_free()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn find(&self, r: &ModelRef) -> Option<&ModelInfo> {
        self.providers.get(&r.provider)?.models.get(&r.model)
    }

    /// Models chosen automatically for `provider` (D-037): `(strong, fast)` specs.
    /// OpenRouter: its free router for both (every free model costs 0 there, so
    /// cost says nothing). Others: stable tool-capable models (also in `live` when
    /// the provider's own list is known); within one provider a higher price means
    /// a bigger model, so the dearest is strong and the cheapest is fast.
    pub fn auto_models(&self, provider: &str, live: Option<&[String]>) -> Option<(String, String)> {
        if provider == "openrouter" {
            let spec = "openrouter/openrouter/free".to_string();
            return Some((spec.clone(), spec));
        }
        let mut usable: Vec<&ModelInfo> = self
            .models(provider, false)
            .into_iter()
            .filter(|m| m.status.is_none())
            .filter(|m| live.is_none_or(|ids| ids.contains(&m.id)))
            .collect();
        // Every NVIDIA model costs 0, so price says nothing there: a fixed order of
        // models from the catalog, the first one still offered wins.
        if let Some((strong, fast)) = preferred(provider) {
            let first = |ids: &[&str]| ids.iter().find(|id| usable.iter().any(|m| m.id == **id)).map(|id| format!("{provider}/{id}"));
            if let (Some(s), Some(f)) = (first(strong), first(fast)) {
                return Some((s, f));
            }
        }
        let price = |m: &ModelInfo| m.cost.as_ref().map_or(0.0, |c| c.input + c.output);
        usable.sort_by(|a, b| price(b).total_cmp(&price(a)).then(a.id.cmp(&b.id)));
        let strong = usable.first()?;
        let fast = usable.last()?;
        Some((format!("{provider}/{}", strong.id), format!("{provider}/{}", fast.id)))
    }
}

/// (strong, fast) model ids in order of preference, for providers where price cannot
/// tell a big model from a small one. Checked live with a tool call on 2026-11-23: the
/// Nemotron models answered in 1–2 s; GLM-5.3 Flash timed out, MiniMax took 68 s;
/// DeepSeek V4.1 Flash and gpt-oss-20b were already gone (410) though still in models.dev.
fn preferred(provider: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    match provider {
        "nvidia" => Some((
            &["nvidia/nemotron-3.5-super-vl-120b-a12b", "z-ai/glm-5.3-flash", "minimaxai/minimax-m3.1-flash"],
            &["nvidia/nemotron-3.5-lightning-30b-a3b", "nvidia/nemotron-3.5-super-vl-120b-a12b"],
        )),
        _ => None,
    }
}

/// Model ids a provider offers right now (OpenAI-compatible `GET /models`).
pub async fn live_models(base_url: &str, key: &str) -> Result<Vec<String>, LlmError> {
    // Short limits: this is a list of names fetched while the human waits, not a
    // generation, so there is no reason to sit on it for minutes.
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .connect_timeout(crate::openrouter::CONNECT_TIMEOUT)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let resp = http
        .get(format!("{}/models", base_url.trim_end_matches('/')))
        .bearer_auth(key)
        .send()
        .await
        .map_err(crate::openrouter::request_error)?;
    let status = resp.status().as_u16();
    let text = resp.text().await.map_err(crate::openrouter::request_error)?;
    match status {
        200..=299 => {}
        401 | 403 => return Err(LlmError::Auth(text.chars().take(300).collect())),
        _ => return Err(LlmError::Provider { status, message: text.chars().take(300).collect() }),
    }
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| LlmError::BadResponse(e.to_string()))?;
    Ok(v["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(String::from)).collect())
}
