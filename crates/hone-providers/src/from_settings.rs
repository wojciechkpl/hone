//! Provider construction from resolved config, shared by `hone` and `honed`.

use std::sync::Arc;

use hone_config::resolve::Effective;
use hone_proto::ModelId;

use crate::{AnthropicProvider, ModelProvider, OllamaProvider, OpenAiProvider};

/// Where Ollama is assumed to listen when the config names no URL.
pub const DEFAULT_OLLAMA_URL: &str = "http://localhost:11434";

/// Why an API provider could not be built for a model.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApiProviderError {
    #[error("{env_var} is not configured on this server.")]
    MissingKey { provider: String, env_var: String },
    #[error("model '{model}' is not an anthropic:, openai: or ollama: model")]
    NotAnApiModel { model: String },
}

/// `[providers.ollama] base_url`, else [`DEFAULT_OLLAMA_URL`], without trailing `/`.
pub fn ollama_base_url(eff: &Effective) -> String {
    eff.ollama
        .base_url
        .as_deref()
        .unwrap_or(DEFAULT_OLLAMA_URL)
        .trim_end_matches('/')
        .to_owned()
}

pub fn anthropic_provider(eff: &Effective, key: String) -> AnthropicProvider {
    match &eff.anthropic.base_url {
        Some(url) => AnthropicProvider::with_base_url(key, url.clone()),
        None => AnthropicProvider::new(key),
    }
}

pub fn openai_provider(eff: &Effective, key: String) -> OpenAiProvider {
    match &eff.openai.base_url {
        Some(url) => OpenAiProvider::with_base_url(key, url.clone()),
        None => OpenAiProvider::new(key),
    }
}

/// The provider for an `anthropic:`, `openai:` or `ollama:` model.
pub fn api_provider(
    model: &ModelId,
    eff: &Effective,
) -> Result<Arc<dyn ModelProvider>, ApiProviderError> {
    let missing =
        |provider: &str, settings: &hone_config::resolve::ProviderSettings, default: &str| {
            ApiProviderError::MissingKey {
                provider: provider.to_owned(),
                env_var: settings
                    .api_key_env
                    .clone()
                    .unwrap_or_else(|| default.to_owned()),
            }
        };
    match model.provider() {
        Some("ollama") => Ok(Arc::new(OllamaProvider::new(ollama_base_url(eff)))),
        Some("anthropic") => {
            let key = eff
                .anthropic
                .api_key
                .clone()
                .ok_or_else(|| missing("anthropic", &eff.anthropic, "ANTHROPIC_API_KEY"))?;
            Ok(Arc::new(anthropic_provider(eff, key)))
        }
        Some("openai") => {
            let key = eff
                .openai
                .api_key
                .clone()
                .ok_or_else(|| missing("openai", &eff.openai, "OPENAI_API_KEY"))?;
            Ok(Arc::new(openai_provider(eff, key)))
        }
        _ => Err(ApiProviderError::NotAnApiModel {
            model: model.as_str().to_owned(),
        }),
    }
}
