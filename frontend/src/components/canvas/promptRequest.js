// Both context review and submission serialize through this boundary.
export function promptRequest(input) {
  return {
    prompt: input.prompt,
    prompt_type: input.promptType || 'standard',
    models: input.models || [],
    system_prompt: input.systemPrompt ?? null,
    temperature: input.temperature ?? 0.7,
    parent_tile_id: input.parentTileId ?? null,
    parent_model_id: input.parentModelId ?? null,
    parent_debate_id: input.parentDebateId ?? null,
    context_mode: input.contextMode || 'none',
    twin_answer_mode: input.twinAnswerMode || 'simulation',
    twin_context_policy: input.contextMode === 'twin' ? 'approved_plus_relevant_candidates' : null,
    twin_llm_provider: input.twinLlmProvider ?? null,
    runtime_provider: input.runtimeProvider ?? null,
    decision_metadata: input.decisionMetadata ?? null,
    reasoning_effort: input.reasoningEffort || 'none',
    position: input.position,
    web_search: input.runtimeProvider === 'ollama' ? false : Boolean(input.webSearch),
    web_search_max_results: input.webSearchMaxResults ?? 5,
    prepared_context_id: input.preparedContextId ?? null,
    synthesis_sources: input.synthesisSources || []
  }
}

export function rememberedRuntime(settings, storage = localStorage) {
  try {
    const saved = JSON.parse(storage.getItem('canvas.runtime-choice'))
    if (['ollama', 'openrouter'].includes(saved?.provider) && Array.isArray(saved.models)) return saved
  } catch { /* First use or an obsolete preference. */ }
  return settings?.ollama_model
    ? { provider: 'ollama', models: [settings.ollama_model] }
    : { provider: 'openrouter', models: settings?.llm_model ? [settings.llm_model] : [] }
}

export function rememberRuntime(provider, models, storage = localStorage) {
  storage.setItem('canvas.runtime-choice', JSON.stringify({ provider, models }))
}
