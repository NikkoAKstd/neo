//! Streaming client for OpenAI Chat Completions and Responses endpoints and the Anthropic Messages API.

mod client;
mod oauth;
mod provider;
mod reasoning;
mod sse;
mod wire;

pub use client::{
    expand_vars, is_output_limit, provider_detail, wire_effort, wire_effort_with, ChatMessage,
    ChatRequest, ErrorClass, KeyList, KeyPool, KeySource, LlmChunk, LlmClient, LlmConfig, LlmError,
    ProviderDetail, VarSource, PROVIDER_DETAIL_MAX,
};
pub use oauth::{
    AzureWorkload, ClientCredentials, Grant, OAuthParams, SecretSource, TokenError, TokenSource,
    AZURE_TOKEN_FILE_ENV,
};
pub use provider::{
    FallbackEvent, FallbackObserver, FallbackReason, FallbackSettings, KeyChoice, LlmProvider,
    ModelCaps, ModelRoute, ModelRouter, ReloadableProvider, RouteCtx, RouteObserver, RoutePolicy,
    RouterError, DEFAULT_COOLDOWN, MAX_COOLDOWN, MAX_FALLBACKS,
};
pub(crate) use reasoning::undated;
pub use reasoning::{table_levels, EffortScale, Levels, Reasoning, LADDER as EFFORT_LADDER};
pub use sse::{SseEvent, SseParser, MAX_EVENT_BYTES};
pub use wire::{with_cache_markers, ApiFormat, ANTHROPIC_MAX_TOKENS, ANTHROPIC_VERSION};
