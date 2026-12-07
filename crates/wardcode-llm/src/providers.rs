//! Model providers with an OpenAI-compatible chat API (D-036). OpenRouter is the
//! default; others are reached through the same adapter with their own address and key.

use crate::openrouter::OpenRouterClient;
use crate::{BoxFuture, ChatRequest, ChatResponse, LlmClient, LlmError, ModelRef};

/// A provider WardCode can talk to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    /// Used in model specs (`groq/<model>`) and to store the key.
    pub id: &'static str,
    pub name: &'static str,
    /// OpenAI-compatible API root (`…/chat/completions`, `…/models`).
    pub base_url: &'static str,
    /// Environment variable that can hold the key.
    pub env: &'static str,
    /// How the provider's keys start: a pasted key is matched to its provider by this.
    pub key_prefix: &'static str,
    /// Where a user creates a key.
    pub keys_url: &'static str,
}

pub const OPENROUTER: Provider = Provider {
    id: "openrouter",
    name: "OpenRouter",
    base_url: crate::openrouter::OPENROUTER_BASE_URL,
    env: crate::openrouter::OPENROUTER_ENV,
    key_prefix: "sk-or-",
    keys_url: "https://openrouter.ai/keys",
};

pub const GROQ: Provider = Provider {
    id: "groq",
    name: "Groq",
    base_url: "https://api.groq.com/openai/v1",
    env: "GROQ_API_KEY",
    key_prefix: "gsk_",
    keys_url: "https://console.groq.com/keys",
};

/// NVIDIA's hosted models (build.nvidia.com): free key, about 40 requests a minute,
/// meant for prototyping (docs/free-providers-2026-11.md).
pub const NVIDIA: Provider = Provider {
    id: "nvidia",
    name: "NVIDIA",
    base_url: "https://integrate.api.nvidia.com/v1",
    env: "NVIDIA_API_KEY",
    key_prefix: "nvapi-",
    keys_url: "https://build.nvidia.com",
};

/// Every provider, the default first.
pub const PROVIDERS: [Provider; 3] = [OPENROUTER, GROQ, NVIDIA];

pub fn provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// The provider a pasted key belongs to, by how it starts.
pub fn detect(key: &str) -> Option<&'static Provider> {
    let key = key.trim();
    PROVIDERS.iter().find(|p| key.starts_with(p.key_prefix))
}

/// Separates the provider from the model in the model strings the team uses
/// (`groq:llama-3.3-70b-versatile`). OpenRouter models have no prefix, so the
/// strings saved before providers existed keep working.
pub const PROVIDER_SEPARATOR: char = ':';

/// The model string the team uses for a `provider/model` spec.
pub fn team_model(spec: &str) -> Result<String, LlmError> {
    let r = ModelRef::parse(spec)?;
    match provider(&r.provider) {
        Some(p) if p.id == OPENROUTER.id => Ok(r.model),
        Some(p) => Ok(format!("{}{PROVIDER_SEPARATOR}{}", p.id, r.model)),
        None => {
            let known: Vec<&str> = PROVIDERS.iter().map(|p| p.id).collect();
            Err(LlmError::InvalidModel(format!("{spec}: unknown provider; known: {}", known.join(", "))))
        }
    }
}

/// Provider and provider-side model id of a team model string.
pub fn split_team_model(model: &str) -> (&'static Provider, &str) {
    for p in PROVIDERS.iter().filter(|p| p.id != OPENROUTER.id) {
        if let Some(rest) = model.strip_prefix(p.id).and_then(|r| r.strip_prefix(PROVIDER_SEPARATOR)) {
            return (p, rest);
        }
    }
    (&OPENROUTER, model)
}

/// The `provider/model` spec of a team model string (the reverse of [`team_model`]).
pub fn spec_of(model: &str) -> String {
    let (p, id) = split_team_model(model);
    format!("{}/{id}", p.id)
}

/// Sends each request to the provider its model belongs to.
pub struct MultiClient {
    clients: Vec<(&'static str, OpenRouterClient)>,
}

impl MultiClient {
    /// `keys`: (provider id, key). Unknown providers are skipped.
    pub fn new(keys: &[(String, String)]) -> Self {
        let clients = keys
            .iter()
            .filter_map(|(id, key)| {
                let p = provider(id)?;
                let client = if p.id == OPENROUTER.id {
                    OpenRouterClient::new(key)
                } else {
                    OpenRouterClient::compatible(key, p.base_url)
                };
                Some((p.id, client))
            })
            .collect();
        Self { clients }
    }

    /// For tests: (provider id, key, base URL).
    pub fn with_base_urls(keys: &[(&str, &str, &str)]) -> Self {
        let clients = keys
            .iter()
            .filter_map(|(id, key, url)| {
                let p = provider(id)?;
                let client = if p.id == OPENROUTER.id {
                    OpenRouterClient::with_base_url(key, url)
                } else {
                    OpenRouterClient::compatible(key, url)
                };
                Some((p.id, client))
            })
            .collect();
        Self { clients }
    }

    /// Providers that have a key.
    pub fn providers(&self) -> Vec<&'static str> {
        self.clients.iter().map(|(id, _)| *id).collect()
    }
}

impl LlmClient for MultiClient {
    fn providers(&self) -> Vec<&'static str> {
        MultiClient::providers(self)
    }

    fn chat(&self, mut request: ChatRequest) -> BoxFuture<'_, Result<ChatResponse, LlmError>> {
        let (p, id) = split_team_model(&request.model);
        let id = id.to_string();
        let client = self.clients.iter().find(|(pid, _)| *pid == p.id).map(|(_, c)| c);
        Box::pin(async move {
            let Some(client) = client else {
                return Err(LlmError::Auth(format!(
                    "no {} API key: add one with /connect (free key: {})",
                    p.name, p.keys_url
                )));
            };
            request.model = id;
            client.chat(request).await
        })
    }
}
