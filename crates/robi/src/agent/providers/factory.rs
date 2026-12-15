//! How a configured provider becomes a `Model`.
//!
//! This is the seam the settings layer plugs into. Nothing here reads an
//! environment variable, a file, or a keychain: a caller hands over a
//! `ProviderSettings` with the credential already loaded, and gets back something
//! the loop can drive.

use std::sync::Arc;

use robi_core::model::Model;
use robi_core::tool::ToolRegistry;

use super::anthropic::AnthropicModel;
use super::catalog::ModelCatalog;
use super::config::{
    ModelId, ProviderSettings, ANTHROPIC_PREFIX, DEEPSEEK_PREFIX, OPENCODE_GO_PREFIX,
};
use super::error::ProviderError;
use super::images::ImageSource;
use super::openai::OpenAiCompatibleModel;

/// Build the model an `Agent` will drive.
///
/// Refuses a model the catalog does not list, and one that cannot call tools, so a
/// misconfiguration fails here with the model's name rather than on the first turn.
///
/// **Which provider.** The model's prefix decides (A11): `ant_` builds the
/// Anthropic adapter, anything else builds the OpenAI-compatible one. The caller
/// (`adapters::model_source`) has already set `settings.id` from that prefix.
///
/// **Switching models.** The session actor resolves the choice before it calls
/// this, and keeps the model for that execution. See D8 in
/// `docs/design/providers-streaming.md`.
///
/// `images` provides the bytes behind a user message's attachments (D11), the
/// same way `tools` provides the request's tool definitions: neither is given to
/// `Model::generate`, so both are wired in at construction.
pub fn build_model(
    mut settings: ProviderSettings,
    tools: Arc<ToolRegistry>,
    images: Arc<dyn ImageSource>,
) -> Result<Arc<dyn Model>, ProviderError> {
    // A11: a legacy bare id (from a setting or session row written before the
    // prefix existed) names OpenCode Go. Normalize it to the prefixed form so the
    // catalog lookup succeeds, whichever path the caller took.
    let bare = settings.model.as_str().to_owned();
    if !bare.starts_with(ANTHROPIC_PREFIX)
        && !bare.starts_with(OPENCODE_GO_PREFIX)
        && !bare.starts_with(DEEPSEEK_PREFIX)
    {
        settings.model = ModelId::new(format!("{OPENCODE_GO_PREFIX}{bare}"));
    }

    let id = settings.model.as_str();
    if id.starts_with(ANTHROPIC_PREFIX) {
        let catalog = Arc::new(ModelCatalog::anthropic());
        let model = AnthropicModel::new(settings, catalog, tools, images)?;
        Ok(Arc::new(model))
    } else if id.starts_with(DEEPSEEK_PREFIX) {
        let catalog = Arc::new(ModelCatalog::deepseek());
        let model = OpenAiCompatibleModel::new(settings, catalog, tools, images)?;
        Ok(Arc::new(model))
    } else {
        let catalog = Arc::new(ModelCatalog::opencode_go());
        let model = OpenAiCompatibleModel::new(settings, catalog, tools, images)?;
        Ok(Arc::new(model))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::providers::catalog::ModelInfo;
    use crate::agent::providers::config::{ApiKey, ModelId};
    use crate::agent::providers::images::ImageSource;
    use crate::agent::providers::ProviderError;
    use robi_core::ids::SessionId;

    fn settings_for(model: &str) -> ProviderSettings {
        ProviderSettings::opencode_go(ApiKey::new("k"), ModelId::new(model))
    }

    /// No attachment is resolved by these construction tests.
    struct NoImages;

    #[async_trait::async_trait]
    impl ImageSource for NoImages {
        async fn image(
            &self,
            _session: SessionId,
            _id: &str,
        ) -> Result<Option<(String, Vec<u8>)>, ProviderError> {
            Ok(None)
        }
    }

    fn no_images() -> Arc<dyn ImageSource> {
        Arc::new(NoImages)
    }

    #[test]
    fn a_known_model_builds() {
        let model = build_model(
            settings_for("ocg_glm-5.3"),
            Arc::new(ToolRegistry::new()),
            no_images(),
        );
        assert!(model.is_ok());
    }

    #[test]
    fn a_known_anthropic_model_builds() {
        // A11: the prefix dispatches the adapter.
        let model = AnthropicModel::new(
            ProviderSettings::anthropic(ApiKey::new("k"), ModelId::new("ant_claude-sonnet-5-5")),
            Arc::new(ModelCatalog::anthropic()),
            Arc::new(ToolRegistry::new()),
            no_images(),
        );
        assert!(model.is_ok());
    }

    #[test]
    fn an_unknown_model_is_refused_at_construction() {
        let error = build_model(
            settings_for("ocg_not-a-model"),
            Arc::new(ToolRegistry::new()),
            no_images(),
        )
        .err()
        .expect("the catalog does not list it");
        assert!(matches!(error, ProviderError::UnknownModel(_)), "{error:?}");
        assert!(
            error.to_string().contains("ocg_not-a-model"),
            "the error names the model: {error}"
        );
    }

    #[test]
    fn a_model_without_tool_support_is_refused_at_construction() {
        // The catalog only lists tool-capable models, so this path is exercised
        // with a catalog that does, which is what a bad regeneration would produce.
        let catalog = Arc::new(ModelCatalog::from_models(vec![ModelInfo {
            id: ModelId::new("ocg_text-only"),
            display_name: "Text Only".to_owned(),
            context_window: 8_192,
            max_output: 1_024,
            supports_tools: false,
            supports_reasoning: false,
            supports_effort: true,
            supports_system_messages: false,
            supports_vision: true,
        }]));

        let error = match OpenAiCompatibleModel::new(
            settings_for("ocg_text-only"),
            catalog,
            Arc::new(ToolRegistry::new()),
            no_images(),
        ) {
            Ok(_) => panic!("a tool-less model cannot drive the loop"),
            Err(error) => error,
        };
        assert!(
            matches!(error, ProviderError::ToolLessModel(_)),
            "{error:?}"
        );
    }

    #[test]
    fn an_effort_on_haiku_still_builds() {
        // A2: Haiku rejects `output_config`, so the request omits it. A global
        // effort must not stop the session from starting.
        let settings =
            ProviderSettings::anthropic(ApiKey::new("k"), ModelId::new("ant_claude-haiku-4-5"))
                .with_reasoning_effort(crate::agent::providers::ReasoningEffort::High);
        AnthropicModel::new(
            settings,
            Arc::new(ModelCatalog::anthropic()),
            Arc::new(ToolRegistry::new()),
            no_images(),
        )
        .expect("Haiku builds; effort is omitted at request build");
    }
}
