//! The models and providers `honed` serves, resolved from the user `config.toml`.
//!
//! See `docs/plans/honed-models-spec.md`.

use hone_config::ConfigError;
use hone_config::resolve::{ConfigLayer, Effective, ModelSource, resolve};
use hone_proto::ModelId;

/// The model `honed` ran before it read any config.
pub const FALLBACK_MODEL: &str = "anthropic:claude-sonnet-4-6";

/// `honed`'s model settings: resolved provider settings, the default model, and the
/// lines `honed` prints at start.
#[derive(Debug, Clone)]
pub struct ServerModels {
    pub effective: Effective,
    pub default_model: ModelId,
    pub notes: Vec<String>,
}

impl ServerModels {
    /// Resolve the user layer only (no project file, no `--model`).
    pub fn from_user_config(
        user: Option<&ConfigLayer>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<ServerModels, ConfigError> {
        let effective = resolve(user, None, None, env)?;
        let mut notes: Vec<String> = effective
            .warnings
            .iter()
            .map(|w| format!("honed: warning: {}: {}", w.path.display(), w.message))
            .collect();
        let mut default_model = ModelId::new(FALLBACK_MODEL);
        if let Some(choice) = &effective.model {
            let path = match &choice.source {
                ModelSource::DefaultModel { path } | ModelSource::Wizard { path } => {
                    Some(path.display().to_string())
                }
                ModelSource::Cli => None,
            };
            let path = path.unwrap_or_default();
            if matches!(
                choice.model.provider(),
                Some("anthropic" | "openai" | "ollama")
            ) {
                notes.push(format!(
                    "honed: default model {} (from {path})",
                    choice.model
                ));
                default_model = choice.model.clone();
            } else {
                notes.push(format!(
                    "honed: warning: {path}: default_model {} can't run in honed (it runs its own tools); using {FALLBACK_MODEL}",
                    choice.model
                ));
            }
        }
        let (provider_settings, default_var) = match default_model.provider() {
            Some("anthropic") => (Some(&effective.anthropic), "ANTHROPIC_API_KEY"),
            Some("openai") => (Some(&effective.openai), "OPENAI_API_KEY"),
            _ => (None, ""),
        };
        if let Some(settings) = provider_settings {
            if settings.api_key.is_none() {
                let var = settings.api_key_env.as_deref().unwrap_or(default_var);
                notes.push(format!(
                    "honed: warning: default model {default_model} needs {var}, which isn't set in honed's environment"
                ));
            }
        }
        Ok(ServerModels {
            effective,
            default_model,
            notes,
        })
    }
}

impl Default for ServerModels {
    /// No user config, the process environment.
    #[allow(clippy::expect_used)]
    fn default() -> Self {
        // SAFETY-of-logic: with no layer there is nothing to validate, so `resolve` has no
        // failing path.
        Self::from_user_config(None, &|k| std::env::var(k).ok())
            .expect("resolving no config layers cannot fail")
    }
}
