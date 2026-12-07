//! WardCode model system (D-017): models referenced as `provider/model#variant`,
//! a models.dev catalog, and provider adapters. The MVP has one adapter:
//! OpenRouter (D-015).

pub mod catalog;
pub mod openrouter;
pub mod providers;

use std::fmt;
use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

/// A model reference in OpenCode format: `provider/model[#variant]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
    pub variant: Option<String>,
}

impl ModelRef {
    pub fn parse(s: &str) -> Result<Self, LlmError> {
        let (main, variant) = match s.split_once('#') {
            Some((m, v)) if !v.is_empty() => (m, Some(v.to_string())),
            Some((m, _)) => (m, None),
            None => (s, None),
        };
        match main.split_once('/') {
            Some((p, m)) if !p.is_empty() && !m.is_empty() => Ok(Self {
                provider: p.to_string(),
                model: m.to_string(),
                variant,
            }),
            _ => Err(LlmError::InvalidModel(s.to_string())),
        }
    }
}

impl fmt::Display for ModelRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.provider, self.model)?;
        if let Some(v) = &self.variant {
            write!(f, "#{v}")?;
        }
        Ok(())
    }
}

/// A tool the model may call.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    /// JSON Schema of the arguments object.
    pub parameters: Value,
}

/// A tool call requested by the model.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// Message role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// One message of a conversation sent to a model.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    pub role: Role,
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
    /// Pictures for models that see images, as `data:image/png;base64,…` URLs (a user
    /// message only). Sent as OpenAI content parts after the text.
    pub images: Vec<String>,
}

impl ChatMessage {
    pub fn system(text: impl Into<String>) -> Self {
        Self { role: Role::System, content: Some(text.into()), tool_calls: vec![], tool_call_id: None, images: vec![] }
    }
    pub fn user(text: impl Into<String>) -> Self {
        Self { role: Role::User, content: Some(text.into()), tool_calls: vec![], tool_call_id: None, images: vec![] }
    }
    pub fn assistant(text: Option<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self { role: Role::Assistant, content: text, tool_calls, tool_call_id: None, images: vec![] }
    }
    pub fn tool_result(call_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            role: Role::Tool,
            content: Some(text.into()),
            tool_calls: vec![],
            tool_call_id: Some(call_id.into()),
            images: vec![],
        }
    }
    /// A user message with pictures (screenshots the agent took with `look`).
    pub fn user_with_images(text: impl Into<String>, images: Vec<String>) -> Self {
        Self { images, ..Self::user(text) }
    }
}

/// A chat completion request. `model` is the provider-side model id.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolDef>,
}

/// The model's reply.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChatResponse {
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    /// Cost in USD reported by the provider (0 for free models).
    pub cost: f64,
    /// Prompt plus completion tokens reported by the provider (0 if not reported).
    pub tokens: u64,
}

/// Errors from model providers.
#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("invalid model reference \"{0}\"; expected provider/model")]
    InvalidModel(String),
    #[error("authentication failed: {0}")]
    Auth(String),
    #[error("rate limited (daily: {daily}): {message}")]
    RateLimited { daily: bool, message: String },
    #[error("payment required: {0}")]
    Payment(String),
    #[error("provider error {status}: {message}")]
    Provider { status: u16, message: String },
    #[error("network error: {0}")]
    Network(String),
    /// The provider took the request and then stopped answering. Not the same as
    /// [`LlmError::Network`]: the connection was there, so waiting on the same model
    /// is the wrong answer — retry a few times, then try another model.
    #[error("the provider stopped answering: {0}")]
    Timeout(String),
    #[error("unexpected response: {0}")]
    BadResponse(String),
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A model provider client.
pub trait LlmClient: Send + Sync {
    fn chat(&self, request: ChatRequest) -> BoxFuture<'_, Result<ChatResponse, LlmError>>;

    /// Providers there is a key for.
    ///
    /// Empty means "not known", which is what a test double says. A caller about to
    /// move to another model asks this first: moving to a provider with no key turns
    /// one failing model into a dead run, and the run is what the owner cares about.
    fn providers(&self) -> Vec<&'static str> {
        Vec::new()
    }
}
