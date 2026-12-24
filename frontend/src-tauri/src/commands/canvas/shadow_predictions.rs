//! Comparator ("shadow") sealed predictions, run after the primary sealed call
//! in the same hidden task when `twin_shadow_predictions_enabled` is on. They
//! exist only so the external evaluation harness can measure skill above
//! baseline; nothing in-app reads them.

use super::sealed_prediction::{SEALED_PREDICTION_MAX_TOKENS, SEALED_PREDICTION_TEMPERATURE};
use super::shared::{ModelClient, ModelProviderRoute};
use crate::services::openrouter::{ChatCompletion, ChatMessage, OpenRouterChatRequest};
use crate::services::twin::{parse_twin_prediction, TwinStore};
use std::sync::Arc;
use tokio::sync::RwLock;

/// Seal the `no_context` (same request, no system prompt) and `reasoning_on`
/// (primary request with reasoning effort "medium", or "high" for a model that
/// refuses "medium"; OpenRouter only) comparators. Each failure is only logged.
/// Lock discipline: no store lock is held across a provider await.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_shadow_predictions(
    twin_store: &Arc<RwLock<TwinStore>>,
    client: &ModelClient,
    model: &str,
    episode_id: &str,
    options: &[String],
    context_version: &str,
    system_prompt: &str,
    user_message: &str,
    primary_reasoning_effort: Option<&str>,
) {
    let messages = || {
        vec![ChatMessage {
            role: "user".to_string(),
            content: user_message.to_string(),
        }]
    };

    let no_context = client
        .complete(OpenRouterChatRequest {
            model,
            messages: messages(),
            system_prompt: None,
            temperature: Some(SEALED_PREDICTION_TEMPERATURE),
            max_tokens: Some(SEALED_PREDICTION_MAX_TOKENS),
            reasoning_effort: primary_reasoning_effort,
            web_search: false,
            web_search_max_results: 0,
        })
        .await;
    seal_shadow(
        twin_store,
        episode_id,
        "no_context",
        no_context,
        options,
        model,
        context_version,
        user_message,
    )
    .await;

    if client.provider != ModelProviderRoute::OpenRouter {
        return;
    }
    let reasoning_on = client
        .complete(OpenRouterChatRequest {
            model,
            messages: messages(),
            system_prompt: Some(system_prompt),
            temperature: Some(SEALED_PREDICTION_TEMPERATURE),
            max_tokens: Some(SEALED_PREDICTION_MAX_TOKENS),
            reasoning_effort: Some("medium"),
            web_search: false,
            web_search_max_results: 0,
        })
        .await;
    seal_shadow(
        twin_store,
        episode_id,
        "reasoning_on",
        reasoning_on,
        options,
        model,
        context_version,
        user_message,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn seal_shadow(
    twin_store: &Arc<RwLock<TwinStore>>,
    episode_id: &str,
    variant: &str,
    result: anyhow::Result<ChatCompletion>,
    options: &[String],
    model: &str,
    context_version: &str,
    user_message: &str,
) {
    let completion = match result {
        Ok(completion) => completion,
        Err(error) => {
            log::warn!("Shadow prediction {variant} call failed for {episode_id}: {error}");
            return;
        }
    };
    let draft = parse_twin_prediction(&completion.content, options);
    let mut store = twin_store.write().await;
    if let Err(error) = store.attach_prediction(
        episode_id,
        Some(variant),
        draft,
        model,
        context_version,
        Some(user_message),
        Some(SEALED_PREDICTION_TEMPERATURE as f32),
        completion.reasoning_effort.as_deref(),
        &[],
    ) {
        log::warn!("Failed to seal {variant} shadow prediction for {episode_id}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::super::sealed_prediction::run_sealed_twin_prediction;
    use super::*;
    use crate::commands::commit_note_write_tests::build_test_state;
    use crate::models::twin::{
        DecisionEpisode, PromotionState, RecordedChoice, RecordedPick, TraceEventType,
    };
    use crate::services::openrouter::{test_http, OpenRouterService};
    use serde_json::{json, Value};

    const REFUSED: (u16, &str) = (400, "Reasoning is mandatory");

    /// Runs the sealed prediction and its comparators. Returns the requests
    /// sent and the saved episode.
    async fn predict(replies: Vec<(u16, &'static str)>) -> (Vec<Value>, DecisionEpisode) {
        let (url, server) = test_http::serve(replies);
        let (state, _vault, _data) = build_test_state();
        let episode = json!({
            "id": "ep", "session_id": "s", "tile_id": "t",
            "decision": "Move?", "options": ["Go", "Stay"],
        });
        state
            .twin_store
            .write()
            .await
            .record_decision_episode(serde_json::from_value(episode).unwrap())
            .unwrap();

        run_sealed_twin_prediction(
            state.twin_store.clone(),
            ModelClient {
                provider: ModelProviderRoute::OpenRouter,
                openrouter: Arc::new(RwLock::new(OpenRouterService::with_base_url(url))),
                ollama: state.ollama.clone(),
            },
            "model".to_string(),
            "s".to_string(),
            "ep".to_string(),
            "Move?".to_string(),
            "Move?".to_string(),
            vec!["Go".to_string(), "Stay".to_string()],
            None,
            Some(("system".to_string(), Vec::new())),
            "ctx".to_string(),
            None,
            true,
        )
        .await;

        let sent = server
            .join()
            .unwrap()
            .iter()
            .map(|body| serde_json::from_str(body).unwrap())
            .collect();
        let episode = state
            .twin_store
            .read()
            .await
            .list_decision_episodes()
            .unwrap()
            .remove(0);
        (sent, episode)
    }

    #[tokio::test]
    async fn comparators_run_with_the_effort_the_primary_got() {
        let answer = (200, r#"{"choices":[{"message":{"content":"Stay"}}]}"#);
        let (sent, episode) = predict(vec![REFUSED, answer, answer, REFUSED, answer]).await;

        let efforts: Vec<_> = sent
            .iter()
            .map(|body| &body["reasoning"]["effort"])
            .collect();
        assert_eq!(efforts, ["none", "low", "low", "medium", "high"]);
        assert_eq!(sent[1]["max_tokens"], sent[2]["max_tokens"]);

        let sealed: Vec<_> = episode
            .twin_prediction
            .iter()
            .chain(&episode.shadow_predictions)
            .map(|prediction| prediction.reasoning_effort.as_deref())
            .collect();
        assert_eq!(sealed, [Some("low"), Some("low"), Some("high")]);
    }

    #[tokio::test]
    async fn a_prediction_cut_off_by_the_token_limit_or_a_filter_is_failed_not_sealed() {
        let reply = r#"{"choices":[{"finish_reason":"length","message":{"content":"{\"predicted_option\": \"Stay\", \"rationale\": \"I would"}}]}"#;
        for reason in ["length", "content_filter", "error"] {
            let cut_off = (200, &*reply.replace("length", reason).leak());
            let (_, episode) = predict(vec![REFUSED, cut_off, cut_off, cut_off]).await;

            assert_eq!(
                episode.prediction_status.as_deref(),
                Some("failed"),
                "{reason}"
            );
            assert!(episode.twin_prediction.is_none());
            assert!(episode.shadow_predictions.is_empty());
        }
    }

    /// A decision outside Twin mode builds its context in the hidden task.
    #[tokio::test]
    async fn a_prediction_sees_no_case_of_its_own_chat_or_of_a_local_one() {
        let (url, server) = test_http::serve(vec![(
            200,
            r#"{"choices":[{"message":{"content":"Stay"}}]}"#,
        )]);
        let (state, _vault, _data) = build_test_state();
        for (session_id, reason, local_only) in [
            ("s", "Move: the rent is high.", false),
            ("local", "Move: the doctor is near.", true),
            ("other", "Move: the sea is near.", false),
        ] {
            let mut store = state.twin_store.write().await;
            let event = store
                .append_trace_event(session_id, TraceEventType::FeedbackRecorded, json!({}))
                .unwrap();
            let choice = RecordedChoice {
                pick: RecordedPick::MatchesMe,
                situation: Vec::new(),
                options: Vec::new(),
                picked: Vec::new(),
                reason: reason.to_string(),
                session_id: session_id.to_string(),
                tile_ids: Vec::new(),
                event,
                local_only,
            };
            let case = store.record_choice(choice).unwrap();
            store
                .review_case(&case.id, PromotionState::Endorsed)
                .unwrap();
        }

        run_sealed_twin_prediction(
            state.twin_store.clone(),
            ModelClient {
                provider: ModelProviderRoute::OpenRouter,
                openrouter: Arc::new(RwLock::new(OpenRouterService::with_base_url(url))),
                ollama: state.ollama.clone(),
            },
            "model".to_string(),
            "s".to_string(),
            "ep".to_string(),
            "Move?".to_string(),
            "Move?".to_string(),
            vec!["Go".to_string(), "Stay".to_string()],
            None,
            None,
            "ctx".to_string(),
            None,
            false,
        )
        .await;

        let sent = server.join().unwrap().concat();
        assert!(sent.contains("the sea is near"));
        assert!(!sent.contains("the rent is high"), "its own chat");
        assert!(!sent.contains("the doctor is near"), "a local chat");
    }
}
