use super::*;
use crate::models::canvas::{CanvasWorkingMemory, PromptTile};
use crate::models::settings::UserSettings;

fn request() -> PromptRequest {
    serde_json::from_value(json!({"prompt":"Compare the alternatives", "models":["local"], "runtime_provider":"ollama", "context_mode":"knowledge_search"})).unwrap()
}

#[test]
fn direct_context_rejects_a_vault_or_endpoint_change_during_assembly() {
    let request = request();
    assert!(request.prepared_context_id.is_none());
    let endpoint = "http://localhost:11434";
    assert!(validate_context_scope("vault-a", endpoint, "vault-b", endpoint).is_err());
    assert!(validate_context_scope("vault-a", endpoint, "vault-a", "http://localhost:11435").is_err());
    assert!(validate_context_scope("vault-a", endpoint, "vault-a", endpoint).is_ok());
}

fn prepared(request: &PromptRequest, session: &CanvasSession) -> HashMap<String, Prepared> {
    HashMap::from([(
        "preview".into(),
        Prepared {
            created: Instant::now(),
            request: request_identity(request),
            session: session_identity(session),
            vault: "vault-a".into(),
            destination: "http://localhost:11434".into(),
            context: ResolvedPromptContext {
                system_prompt: Some("Exactly the reviewed snapshot".into()),
                messages: vec![crate::services::openrouter::ChatMessage {
                    role: "user".into(),
                    content: request.prompt.clone(),
                }],
                ..Default::default()
            },
        },
    )])
}

#[test]
fn prepared_context_is_consumed_exactly_once_without_reassembly() {
    let request = request();
    let session = CanvasSession::default();
    let mut entries = prepared(&request, &session);
    let result = consume_prepared(
        &mut entries,
        "preview",
        &request,
        &session,
        "vault-a",
        "http://localhost:11434",
    )
    .unwrap();
    assert_eq!(
        result.system_prompt.as_deref(),
        Some("Exactly the reviewed snapshot")
    );
    assert_eq!(result.messages[0].content, request.prompt);
    assert!(consume_prepared(
        &mut entries,
        "preview",
        &request,
        &session,
        "vault-a",
        "http://localhost:11434"
    )
    .is_err());
}

#[test]
fn prepared_context_rejects_changed_prompt_model_parent_and_sources() {
    let request = request();
    let session = CanvasSession::default();
    let mut variants = vec![request.clone(); 4];
    variants[0].prompt = "Changed question".into();
    variants[1].models = vec!["different-local-model".into()];
    variants[2].parent_tile_id = Some("different-branch".into());
    variants[3]
        .synthesis_sources
        .push(crate::models::canvas_context::SynthesisSource {
            tile_id: "t".into(),
            model_id: "m".into(),
            response_id: "r".into(),
        });
    for changed in variants {
        let mut entries = prepared(&request, &session);
        assert!(consume_prepared(
            &mut entries,
            "preview",
            &changed,
            &session,
            "vault-a",
            "http://localhost:11434"
        )
        .is_err());
        assert!(entries.is_empty());
    }
}

#[test]
fn prepared_context_rejects_changed_vault_endpoint_session_and_expiration() {
    let request = request();
    let session = CanvasSession::default();
    for (vault, endpoint) in [
        ("vault-b", "http://localhost:11434"),
        ("vault-a", "http://localhost:11435"),
    ] {
        assert!(consume_prepared(
            &mut prepared(&request, &session),
            "preview",
            &request,
            &session,
            vault,
            endpoint
        )
        .is_err());
    }
    let mut changed = session.clone();
    changed.working_memory.question = "A new constraint".into();
    assert!(consume_prepared(
        &mut prepared(&request, &session),
        "preview",
        &request,
        &changed,
        "vault-a",
        "http://localhost:11434"
    )
    .is_err());
    let mut entries = prepared(&request, &session);
    entries.get_mut("preview").unwrap().created = Instant::now() - Duration::from_secs(301);
    assert!(consume_prepared(
        &mut entries,
        "preview",
        &request,
        &session,
        "vault-a",
        "http://localhost:11434"
    )
    .is_err());
}

#[test]
fn preview_runtime_inherits_local_parent_before_resolution() {
    let mut request = request();
    request.runtime_provider = None;
    request.models.clear();
    request.parent_tile_id = Some("parent".into());
    request.parent_model_id = Some("local".into());
    let session = CanvasSession {
        prompt_tiles: vec![PromptTile {
            id: "parent".into(),
            runtime_provider: Some("ollama".into()),
            models: vec!["local".into()],
            ..Default::default()
        }],
        ..Default::default()
    };
    let settings = UserSettings::default();
    inherit_prompt_runtime(&mut request, &session, &settings).unwrap();
    let route = resolve_runtime_route(
        &request.prompt_type,
        &request.context_mode,
        request.runtime_provider.as_deref(),
        request.twin_llm_provider.as_deref(),
        &settings,
    )
    .unwrap();
    assert_eq!(
        route.provider,
        super::super::shared::ModelProviderRoute::Ollama
    );
    assert_eq!(effective_model_ids(&route, &request.models), vec!["local"]);
}

#[test]
fn receipt_records_actual_memory_not_parent_presence_and_preserves_status() {
    let mut request = request();
    request.parent_tile_id = Some("parent".into());
    let mut context = ResolvedPromptContext::default();
    assert!(!receipt(&request, &context).includes_memory);
    context.included_memory = Some("Compiled constraints actually supplied".into());
    assert!(receipt(&request, &context).includes_memory);
    assert_eq!(receipt(&request, &context).memory, context.included_memory);
    for status in ["error", "no_matches", "filtered", "included"] {
        context.retrieval_status = status.into();
        assert_eq!(receipt(&request, &context).status, status);
    }
    request.context_mode = ContextMode::None;
    assert_eq!(receipt(&request, &context).status, "not_requested");
}

#[test]
fn retrieval_error_preview_cannot_be_consumed_as_empty_success() {
    let request = request();
    let session = CanvasSession::default();
    let mut entries = prepared(&request, &session);
    entries.get_mut("preview").unwrap().context.retrieval_error = Some("index unavailable".into());
    let error = consume_prepared(
        &mut entries,
        "preview",
        &request,
        &session,
        "vault-a",
        "http://localhost:11434",
    )
    .unwrap_err();
    assert!(error.contains("index unavailable"));
    assert!(entries.is_empty());
}

#[test]
fn response_receipt_is_optional_for_legacy_data_and_independent_per_response() {
    let response = crate::models::canvas::ModelResponse::default();
    let mut legacy = serde_json::to_value(&response).unwrap();
    legacy.as_object_mut().unwrap().remove("context_receipt");
    let loaded: crate::models::canvas::ModelResponse = serde_json::from_value(legacy).unwrap();
    assert!(loaded.context_receipt.is_none());
    let mut first = response.clone();
    first.context_receipt = Some(CanvasContextReceipt {
        system_prompt: Some("first evidence".into()),
        ..Default::default()
    });
    let mut second = response;
    second.context_receipt = Some(CanvasContextReceipt {
        system_prompt: Some("later evidence".into()),
        ..Default::default()
    });
    assert_ne!(
        first.context_receipt.unwrap().system_prompt,
        second.context_receipt.unwrap().system_prompt
    );
}

#[test]
fn snapshot_tracks_branch_memory_even_with_same_parent_ids() {
    let session = CanvasSession::default();
    let mut changed = session.clone();
    changed.branch_memories.insert(
        "tile::model".into(),
        CanvasWorkingMemory {
            question: "Updated evidence".into(),
            ..Default::default()
        },
    );
    assert_ne!(session_identity(&session), session_identity(&changed));
}

#[test]
fn synthesis_uses_selected_response_receipt_and_excludes_siblings() {
    let mut selected = crate::models::canvas::ModelResponse {
        id: "selected-response".into(),
        content: "Selected conclusion".into(),
        status: ResponseStatus::Completed,
        ..Default::default()
    };
    selected.context_receipt = Some(CanvasContextReceipt {
        memory: Some("Preserved memory constraint".into()),
        messages: vec![ContextMessage {
            role: "assistant".into(),
            content: "Actual earlier branch context".into(),
        }],
        system_prompt: Some("Exact evidence-bearing system text".into()),
        notes: vec![crate::models::canvas::TileContextNote {
            id: "actual-source".into(),
            title: "Actual evidence".into(),
            snippet: "Exactly included material".into(),
            score: 1.0,
            pinned: false,
        }],
        ..Default::default()
    });
    let sibling = crate::models::canvas::ModelResponse {
        id: "sibling-response".into(),
        content: "Sibling must stay out".into(),
        status: ResponseStatus::Completed,
        ..Default::default()
    };
    let session = CanvasSession {
        prompt_tiles: vec![PromptTile {
            id: "tile".into(),
            prompt: "Selected question".into(),
            responses: HashMap::from([("local".into(), selected), ("sibling".into(), sibling)]),
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut request = request();
    request
        .synthesis_sources
        .push(crate::models::canvas_context::SynthesisSource {
            tile_id: "tile".into(),
            model_id: "local".into(),
            response_id: "selected-response".into(),
        });
    let mut context = ResolvedPromptContext::default();
    append_synthesis_sources(&session, &request, &mut context).unwrap();
    let prompt = context.system_prompt.unwrap();
    assert!(prompt.contains("[SOURCE:selected-response]"));
    assert!(prompt.contains("Selected question"));
    assert!(prompt.contains("Exactly included material"));
    assert!(prompt.contains("Preserved memory constraint"));
    assert!(prompt.contains("Actual earlier branch context"));
    assert!(prompt.contains("Exact evidence-bearing system text"));
    assert!(!prompt.contains("Sibling must stay out"));
    request.synthesis_sources[0].response_id = "stale-response".into();
    assert!(
        append_synthesis_sources(&session, &request, &mut ResolvedPromptContext::default())
            .is_err()
    );
}

#[test]
fn synthesis_rejects_multi_model_and_decision_record_prompts() {
    let session = CanvasSession::default();
    let mut request = request();
    request
        .synthesis_sources
        .push(crate::models::canvas_context::SynthesisSource {
            tile_id: "t".into(),
            model_id: "m".into(),
            response_id: "r".into(),
        });
    request.models.push("second-model".into());
    assert!(
        append_synthesis_sources(&session, &request, &mut ResolvedPromptContext::default())
            .unwrap_err()
            .contains("one model")
    );
    request.models.pop();
    request.prompt_type = crate::models::canvas::PromptType::Decision;
    assert!(
        append_synthesis_sources(&session, &request, &mut ResolvedPromptContext::default())
            .unwrap_err()
            .contains("ordinary prompt")
    );
}
