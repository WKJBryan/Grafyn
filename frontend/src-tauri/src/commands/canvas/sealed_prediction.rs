//! The hidden prediction that is sealed before the user chooses.

use super::shared::{ModelClient, ModelProviderRoute};
use super::twin_prompt::{
    apply_twin_context_budget, build_twin_context_prompt, decision_context_query,
    has_twin_identity, TwinContextPromptParams, MAX_TWIN_CASE_CONTEXT, TWIN_CONTEXT_TOKEN_BUDGET,
};
use crate::models::canvas::{DecisionPromptMetadata, PromptType, TwinAnswerMode};
use crate::models::twin::{ConstitutionSetup, PromptTarget};
use crate::services::openrouter::{ChatMessage, OpenRouterChatRequest};
use crate::services::twin::{parse_twin_prediction, TwinStore};
use std::sync::Arc;
use tokio::sync::RwLock;

/// Temperature sent on the hidden sealed-prediction call (recorded at seal).
pub(super) const SEALED_PREDICTION_TEMPERATURE: f64 = 0.2;
pub(super) const SEALED_PREDICTION_MAX_TOKENS: u32 = 600;

/// User message for the hidden sealed-prediction call. With a configured
/// Twin Identity the framing is immersed first person; the fallback is a
/// neutral decision-support instruction. Disclosure language lives in the
/// app UI, never in model-facing prompts.
fn build_twin_prediction_user_message(
    setup: &ConstitutionSetup,
    decision: &str,
    options: &[String],
    stakes: Option<&str>,
) -> String {
    let immersed = has_twin_identity(setup);
    let mut message = String::new();
    if immersed {
        let name = setup
            .twin_name
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_string();
        message.push_str(&format!(
            "I am {}. The decision in front of me: {}\n",
            name,
            decision.trim()
        ));
    } else {
        message.push_str(&format!(
            "Decision under consideration: {}\n",
            decision.trim()
        ));
    }
    if let Some(stakes) = stakes {
        if !stakes.trim().is_empty() {
            message.push_str(&format!("Stakes: {}\n", stakes.trim()));
        }
    }
    message.push_str("My options:\n");
    for (index, option) in options.iter().enumerate() {
        message.push_str(&format!("{}. {}\n", index + 1, option));
    }
    if immersed {
        message.push_str(
            "\nWhich option do I choose? I answer with only this JSON object and nothing else:\n",
        );
    } else {
        message.push_str(
            "\nGiven the context above, determine which option best fits this decision-maker's \
             documented values, constitution, and past decisions. Respond with only this JSON \
             object and nothing else:\n",
        );
    }
    message.push_str(&format!(
        "{{\"predicted_option\": \"<option text>\", \"option_index\": <option number from the list above>, \
         \"confidence\": <0.0 to 1.0>, \"option_probabilities\": [<{} numbers from 0.0 to 1.0, one per option, \
         in list order>], \"rationale\": \"<one or two sentences>\"}}",
        options.len()
    ));
    message
}

/// The hidden sealed-prediction call. Runs in its own spawned task, never
/// touches the window, and never blocks the visible streaming flow. Lock
/// discipline: collect owned data under the store lock, drop it, await the
/// provider, then re-lock to attach.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_sealed_twin_prediction(
    twin_store: Arc<RwLock<TwinStore>>,
    client: ModelClient,
    prediction_model: String,
    session_id: String,
    episode_id: String,
    prompt: String,
    decision: String,
    options: Vec<String>,
    stakes: Option<String>,
    twin_context_prompt: Option<(String, Vec<String>)>,
    context_version: String,
    decision_metadata: Option<DecisionPromptMetadata>,
    shadow_predictions_enabled: bool,
) {
    let built = {
        let mut store = twin_store.write().await;
        let setup = match store.get_constitution_setup() {
            Ok(setup) => setup,
            Err(error) => {
                log::warn!("Sealed prediction setup load failed for {episode_id}: {error}");
                let _ = store.mark_twin_prediction_failed(&episode_id);
                return;
            }
        };

        let (system_prompt, context_refs) = if let Some(context) = twin_context_prompt {
            context
        } else {
            // Non-Twin-context decision tile: build a twin-only context on
            // the spot so predictions cover every decision, not just
            // Twin-mode ones (skipping them would bias the eval sample).
            let query = decision_context_query(&prompt, decision_metadata.as_ref());
            let selections = store.select_twin_context(
                &prompt,
                &query,
                PromptTarget {
                    episode_id: Some(&episode_id),
                    session_id: Some(&session_id),
                    runs_locally: client.provider == ModelProviderRoute::Ollama,
                },
                MAX_TWIN_CASE_CONTEXT,
            );
            match selections {
                Ok((approved, candidates, constitution_items, action_gaps, cases, changes)) => {
                    let selection = apply_twin_context_budget(
                        cases,
                        changes,
                        constitution_items,
                        approved,
                        candidates,
                        action_gaps,
                        Vec::new(),
                        &[],
                        TWIN_CONTEXT_TOKEN_BUDGET,
                    );
                    let answer_mode = if has_twin_identity(&setup) {
                        TwinAnswerMode::Simulation
                    } else {
                        TwinAnswerMode::Advisor
                    };
                    let prompt = build_twin_context_prompt(TwinContextPromptParams {
                        setup: &setup,
                        selected: &selection,
                        answer_mode: &answer_mode,
                        prompt_type: &PromptType::Decision,
                        decision_metadata: decision_metadata.as_ref(),
                    });
                    (prompt, selection.ids())
                }
                Err(error) => {
                    log::warn!("Sealed prediction context build failed for {episode_id}: {error}");
                    let _ = store.mark_twin_prediction_failed(&episode_id);
                    return;
                }
            }
        };

        let user_message =
            build_twin_prediction_user_message(&setup, &decision, &options, stakes.as_deref());
        (system_prompt, context_refs, user_message)
    };
    let (system_prompt, context_refs, user_message) = built;

    // OpenRouter gets reasoning effort "none"; Ollama has no such setting.
    let mut reasoning_effort =
        (client.provider == ModelProviderRoute::OpenRouter).then(|| "none".to_string());
    let result = client
        .complete(OpenRouterChatRequest {
            model: &prediction_model,
            messages: vec![ChatMessage {
                role: "user".to_string(),
                content: user_message.clone(),
            }],
            system_prompt: Some(&system_prompt),
            temperature: Some(SEALED_PREDICTION_TEMPERATURE),
            max_tokens: Some(SEALED_PREDICTION_MAX_TOKENS),
            reasoning_effort: reasoning_effort.as_deref(),
            web_search: false,
            web_search_max_results: 0,
        })
        .await;

    match result {
        Ok(completion) => {
            // The comparators must run with the effort this model accepted.
            reasoning_effort = completion.reasoning_effort;
            let draft = parse_twin_prediction(&completion.content, &options);
            let mut store = twin_store.write().await;
            if let Err(error) = store.attach_prediction(
                &episode_id,
                None,
                draft,
                &prediction_model,
                &context_version,
                Some(&user_message),
                Some(SEALED_PREDICTION_TEMPERATURE as f32),
                reasoning_effort.as_deref(),
                &context_refs,
            ) {
                log::warn!("Failed to seal twin prediction for {episode_id}: {error}");
            }
        }
        Err(error) => {
            log::warn!("Sealed twin prediction call failed for {episode_id}: {error}");
            let mut store = twin_store.write().await;
            let _ = store.mark_twin_prediction_failed(&episode_id);
        }
    }

    // Comparators run whether or not the primary succeeded.
    if shadow_predictions_enabled {
        super::shadow_predictions::run_shadow_predictions(
            &twin_store,
            &client,
            &prediction_model,
            &episode_id,
            &options,
            &context_version,
            &system_prompt,
            &user_message,
            reasoning_effort.as_deref(),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::super::twin_prompt::TwinContextSelection;
    use super::*;
    use crate::commands::canvas::test_support::test_twin_identity_setup;

    #[test]
    fn sealed_prediction_prompt_is_immersed_with_identity_and_never_meta_framed() {
        let setup = test_twin_identity_setup();
        let options = vec!["Ship now".to_string(), "Wait a sprint".to_string()];
        let user_message = build_twin_prediction_user_message(
            &setup,
            "Ship the importer before polish?",
            &options,
            Some("Launch trust"),
        );
        let selected = TwinContextSelection::default();
        let system_prompt = build_twin_context_prompt(TwinContextPromptParams {
            setup: &setup,
            selected: &selected,
            answer_mode: &TwinAnswerMode::Simulation,
            prompt_type: &PromptType::Decision,
            decision_metadata: None,
        });

        assert!(user_message.contains("I am Alex Chen."));
        assert!(user_message.contains("Which option do I choose?"));
        assert!(user_message.contains("1. Ship now"));
        assert!(user_message.contains("2. Wait a sprint"));
        assert!(user_message.contains("predicted_option"));
        assert!(user_message.contains(
            "\"option_probabilities\": [<2 numbers from 0.0 to 1.0, one per option, in list order>]"
        ));

        // The full model-facing prompt must never meta-frame the twin.
        let full_prompt = format!("{system_prompt}\n{user_message}").to_lowercase();
        for forbidden in [
            "simulate",
            "roleplay",
            "role-play",
            "predict what the user",
            "what would the user",
            "pretend to be",
        ] {
            assert!(
                !full_prompt.contains(forbidden),
                "model-facing prompt contains forbidden meta-framing: {forbidden}"
            );
        }
    }

    #[test]
    fn sealed_prediction_prompt_uses_advisor_framing_without_identity() {
        let options = vec!["Ship now".to_string(), "Wait a sprint".to_string()];
        let user_message = build_twin_prediction_user_message(
            &ConstitutionSetup::default(),
            "Ship the importer before polish?",
            &options,
            None,
        );

        assert!(!user_message.contains("I am "));
        assert!(user_message.contains("best fits this decision-maker's"));
        assert!(user_message.contains("predicted_option"));
    }
}
