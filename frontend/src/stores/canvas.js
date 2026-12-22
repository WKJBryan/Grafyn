import { defineStore } from 'pinia'
import { ref, shallowRef, computed, triggerRef } from 'vue'
import { canvas as canvasApi, twin as twinApi } from '@/api/client'
import { useAsyncOperation } from '@/composables/useAsyncOperation'

const DEFAULT_WEB_SEARCH_MAX_RESULTS = 5
export const THINK_HARDER_WEB_SEARCH_MAX_RESULTS = 8
// Upper bound; the debate usually stops earlier, once no one changes position for a round.
const DEFAULT_DEBATE_MAX_ROUNDS = 4
const REASONING_EFFORTS =['none', 'minimal', 'low', 'medium', 'high', 'xhigh']
export const THINK_HARDER_PROMPT = 'Think harder and improve your previous answer.'
const THINK_HARDER_SYSTEM_PROMPT = [
  'You are revisiting your immediately previous answer.',
  'Think more carefully before responding.',
  'Verify factual claims when possible, correct any mistakes, consider edge cases, and improve clarity.',
  'If web results are available, use them to increase accuracy.',
  'Return the improved answer directly and call out any remaining uncertainty briefly.'
].join(' ')

export function branchMemoryKey(tileId, modelId) {
  return `${tileId}::${modelId}`
}

function isNonEmptyDream(memory) {
  if (!memory) return false
  const textFields = [memory.goal, memory.discussed, memory.nuances, memory.summary, memory.question]
  if (textFields.some(value => typeof value === 'string' && value.trim())) return true
  return [memory.constraints, memory.open_questions, memory.decisions, memory.tried, memory.model_positions]
    .some(list => Array.isArray(list) && list.length > 0)
}

function mostRecentBranchKey(branchMemories) {
  let bestKey = null
  let bestTs = ''
  for (const [key, memory] of Object.entries(branchMemories || {})) {
    const ts = memory?.updated_at || ''
    if (bestKey === null || ts > bestTs) {
      bestKey = key
      bestTs = ts
    }
  }
  return bestKey
}

export function resolveToolbarMemory(branchMemories, selectedKey = null) {
  const memories = branchMemories || {}
  const key = selectedKey || mostRecentBranchKey(memories)
  if (!key) return null
  const memory = memories[key]
  return isNonEmptyDream(memory) ? memory : null
}

export const useCanvasStore = defineStore('canvas', () => {
  // State
  const sessions = ref([])
  const currentSession = ref(null)
  const availableModels = ref([])
  const loading = ref(false)
  const sessionLoadFailed = ref(false)
  let latestSessionLoad = 0
  const { run } = useAsyncOperation(loading)
  // shallowRef avoids deep reactivity tracking — these update on every streaming chunk,
  // so deep proxying wastes cycles. Use triggerRef() after mutations to notify watchers.
  const streamingModels = shallowRef(new Set())
  const streamingModelCounts = new Map()
  // Debate streaming state: { [debateId]: { currentRound, models: { [modelId]: text }, completedRounds: [] } }
  // Kept as ref() (not shallowRef) because deeply nested mutations need automatic reactivity for streaming display
  const debateStreamingContent = ref({})

  // shallowRef mutation helpers — wrap mutation + triggerRef
  function addStreaming(modelId) {
    const count = streamingModelCounts.get(modelId) || 0
    streamingModelCounts.set(modelId, count + 1)
    streamingModels.value.add(modelId)
    triggerRef(streamingModels)
  }

  function removeStreaming(modelId) {
    const count = streamingModelCounts.get(modelId) || 0
    if (count <= 1) {
      streamingModelCounts.delete(modelId)
      streamingModels.value.delete(modelId)
    } else {
      streamingModelCounts.set(modelId, count - 1)
    }
    triggerRef(streamingModels)
  }

  // Tracks streaming keys owned by a single in-flight operation (sendPrompt /
  // addModelToTile / regenerateResponse). Single-ownership rule: the operation's own
  // complete/error handler clears a key the moment that model finishes, and the
  // operation's outer `finally` only clears whatever keys are still pending (crash
  // safety) — so a given addStreaming() call is decremented exactly once,
  // never both by the handler AND by the outer finally.
  function createStreamingTracker() {
    const pending = new Set()
    return {
      mark(key) {
        if (!pending.has(key)) {
          pending.add(key)
          addStreaming(key)
        }
      },
      clear(key) {
        if (pending.delete(key)) removeStreaming(key)
      },
      finalize() {
        pending.forEach(key => removeStreaming(key))
        pending.clear()
      }
    }
  }

  function normalizeReasoningEffort(reasoningEffort) {
    return REASONING_EFFORTS.includes(reasoningEffort) ? reasoningEffort : 'none'
  }

  function compareReasoningEffort(left, right) {
    return REASONING_EFFORTS.indexOf(normalizeReasoningEffort(left)) -
      REASONING_EFFORTS.indexOf(normalizeReasoningEffort(right))
  }

  function maxReasoningEffort(efforts) {
    return efforts.reduce((max, effort) => (
      compareReasoningEffort(effort, max) > 0 ? normalizeReasoningEffort(effort) : max
    ), 'none')
  }

  function normalizeSession(session) {
    if (!session?.prompt_tiles) return session

    return {
      ...session,
      prompt_tiles: session.prompt_tiles.map(tile => ({
        ...tile,
        prompt_type: tile.prompt_type || 'standard',
        reasoning_effort: normalizeReasoningEffort(tile.reasoning_effort),
        decision_metadata: tile.decision_metadata || null,
        decision_episode_id: tile.decision_episode_id || null,
        responses: tile.responses || {}
      })),
      debates: (session.debates || []).map(debate => ({
        ...debate,
        reasoning_effort: normalizeReasoningEffort(debate.reasoning_effort)
      })),
      branch_memories: session.branch_memories || {}
    }
  }

  // Silent reconciliation for `session_saved` events fired mid-stream by sendPrompt /
  // addModelToTile / regenerateResponse. Unlike loadSession(), this must NOT touch the
  // global `loading` flag (that flag drives CanvasContainer's full-screen overlay —
  // toggling it on every background disk save produced a loading flash on every prompt
  // completion) and must NOT replace currentSession wholesale, which would (a) wipe
  // content for models still mid-stream when the save landed, and (b) snap tile/node
  // positions back to their pre-drag values if the user dragged something inside the
  // ~150ms position-debounce window (_debouncedPersist).
  //
  // Merge rule: for any tile/debate/response that exists locally, keep the LOCAL
  // position (the server can never have a newer position than the client that set it —
  // positions only ever originate from local drags) and keep LOCAL response
  // content/status for any model still marked streaming (the server's disk copy
  // predates the in-flight chunks) or already finished while the disk copy is not. Everything else — prompt text,
  // normalized status fields, tiles/debates the server knows about that we haven't seen
  // a broadcast event for yet — is taken from the fresh server fetch. Tiles/debates that
  // exist locally but are NOT yet in the server's fetch (e.g. a concurrent operation's
  // tile_created that hasn't been persisted yet) are kept as-is, never dropped.
  function mergeById(localItems, fetchedItems, mergeOne) {
    const fetchedById = new Map(fetchedItems.map(item => [item.id, item]))
    const merged = localItems.map(localItem => {
      const fetchedItem = fetchedById.get(localItem.id)
      if (!fetchedItem) return localItem
      fetchedById.delete(localItem.id)
      return mergeOne(localItem, fetchedItem)
    })
    merged.push(...fetchedById.values())
    return merged
  }

  function mergeStreamingSafeResponse(localResponse, fetchedResponse, streamingKey) {
    if (!localResponse) return fetchedResponse
    const isFinished = response => ['completed', 'error'].includes(response.status)
    const finishedBeforeSave = isFinished(localResponse) && !isFinished(fetchedResponse)
    if (streamingModels.value.has(streamingKey) || finishedBeforeSave) {
      return { ...localResponse, model_name: fetchedResponse.model_name }
    }
    return { ...fetchedResponse, position: localResponse.position || fetchedResponse.position }
  }

  function mergeSavedSession(fetched) {
    // Stale-save guard: session_saved can arrive for a session the user has already
    // switched away from (its stream finishing in the background). Applying that fetch
    // would render session A's tiles under /canvas/B — drop it instead. The switched-to
    // session was loaded fresh by loadSession(), and A's save will be re-read from disk
    // the next time A is opened, so nothing is lost.
    if (!currentSession.value || currentSession.value.id !== fetched.id) return

    const mergedTiles = mergeById(currentSession.value.prompt_tiles, fetched.prompt_tiles, (localTile, fetchedTile) => {
      const responses = {}
      for (const [modelId, fetchedResponse] of Object.entries(fetchedTile.responses || {})) {
        responses[modelId] = mergeStreamingSafeResponse(
          localTile.responses?.[modelId],
          fetchedResponse,
          `${localTile.id}:${modelId}`
        )
      }
      // A model added while this copy was loading is not in it yet.
      for (const [modelId, localResponse] of Object.entries(localTile.responses || {})) {
        if (!responses[modelId] && streamingModels.value.has(`${localTile.id}:${modelId}`)) responses[modelId] = localResponse
      }
      return {
        ...fetchedTile,
        position: localTile.position || fetchedTile.position,
        responses
      }
    })

    const mergedDebates = mergeById(currentSession.value.debates || [], fetched.debates || [], (localDebate, fetchedDebate) => ({
      ...fetchedDebate,
      position: localDebate.position || fetchedDebate.position
    }))

    currentSession.value = {
      ...fetched,
      viewport: currentSession.value.viewport ?? fetched.viewport,
      prompt_tiles: mergedTiles,
      debates: mergedDebates
    }
  }

  function applyWorkingMemoryUpdate(data) {
    if (!currentSession.value || currentSession.value.id !== data.session_id) return
    if (!data.branch_key) return

    currentSession.value = {
      ...currentSession.value,
      branch_memories: {
        ...(currentSession.value.branch_memories || {}),
        [data.branch_key]: data.working_memory
      }
    }
  }

  function applyContextNotes(data) {
    const tile = currentSession.value?.prompt_tiles.find(t => t.id === data.tile_id)
    if (tile) tile.context_notes = data.notes || []
  }

  // Replace a debate with the backend's latest state, keeping the local position
  // so a drag in progress isn't undone.
  function applyDebateUpdate(debate) {
    if (!currentSession.value || !debate?.id) return
    currentSession.value = {
      ...currentSession.value,
      debates: (currentSession.value.debates || []).map(existing =>
        existing.id === debate.id
          ? {
              ...debate,
              position: existing.position || debate.position,
              reasoning_effort: normalizeReasoningEffort(debate.reasoning_effort)
            }
          : existing
      )
    }
  }

  // Record which side of a finished debate convinced the user (saved as twin evidence).
  async function recordDebateVerdict(debateId, winnerModelId, rationale) {
    if (!currentSession.value) {
      throw new Error('No active session')
    }
    const sessionId = currentSession.value.id
    const debate = await canvasApi.recordDebateVerdict(sessionId, debateId, {
      winner_model_id: winnerModelId || null,
      rationale: rationale?.trim() || null
    })
    if (currentSession.value?.id === sessionId) applyDebateUpdate(debate)
    return debate
  }

  function applyDebateRecapUpdate(data) {
    if (!currentSession.value || currentSession.value.id !== data.session_id) return
    currentSession.value = {
      ...currentSession.value,
      debates: (currentSession.value.debates || []).map(debate =>
        debate.id === data.debate_id ? { ...debate, recap: data.recap } : debate
      )
    }
  }

  // The session list is fetched only when the view opens, so its rows are kept current here.
  function updateSessionRow(session) {
    const row = sessions.value.find(s => s.id === session.id)
    if (row) Object.assign(row, { tile_count: session.prompt_tiles.length, updated_at: session.updated_at })
  }

  // Silent refetch used by `session_saved` handlers — does NOT set `loading`, does NOT
  // replace currentSession wholesale. See mergeSavedSession() for the merge rule.
  const latestReconcile = new Map()
  async function reconcileSessionSaved(sessionId, endedDebateId = null) {
    const request = (latestReconcile.get(sessionId) || 0) + 1
    latestReconcile.set(sessionId, request)
    try {
      const fetched = normalizeSession(await canvasApi.get(sessionId))
      // A copy read before a newer save can hold the old text of an answer that has finished since.
      const isLatest = latestReconcile.get(sessionId) === request
      if (isLatest) mergeSavedSession(fetched)
      // A debate is saved before it runs, so an ended one that is not in the save was deleted.
      if (endedDebateId && currentSession.value?.id === sessionId && !fetched.debates.some(d => d.id === endedDebateId)) {
        currentSession.value.debates = currentSession.value.debates.filter(d => d.id !== endedDebateId)
      }
      if (isLatest) updateSessionRow(fetched)
    } catch (err) {
      console.error('Failed to reconcile canvas session after save:', err)
    }
  }

  // Getters
  const promptTiles = computed(() => currentSession.value?.prompt_tiles || [])
  const debates = computed(() => currentSession.value?.debates || [])
  const hasSession = computed(() => currentSession.value !== null)

  // Actions
  async function loadSessions() {
    loading.value = true
    try {
      sessions.value = await canvasApi.list()
    } finally {
      loading.value = false
    }
  }

  async function loadSession(sessionId) {
    const request = ++latestSessionLoad
    loading.value = true
    sessionLoadFailed.value = false
    try {
      const session = normalizeSession(await canvasApi.get(sessionId))
      if (request === latestSessionLoad) currentSession.value = session
    } catch (err) {
      console.error('Failed to load canvas session:', err)
      if (request !== latestSessionLoad) return
      sessionLoadFailed.value = true
      if (currentSession.value?.id !== sessionId) currentSession.value = null
    } finally {
      if (request === latestSessionLoad) loading.value = false
    }
  }

  async function createSession(data = {}) {
    return run(async () => {
      const session = normalizeSession(await canvasApi.create(data))
      sessions.value.unshift({ ...session, tile_count: 0 })
      currentSession.value = session
      return session
    })
  }

  async function deleteSession(sessionId) {
    try {
      await canvasApi.delete(sessionId)
      sessions.value = sessions.value.filter(s => s.id !== sessionId)

      if (currentSession.value?.id === sessionId) {
        currentSession.value = null
      }
    } catch (err) {
      console.error('Failed to delete canvas session:', err)
      throw err
    }
  }

  async function loadModels() {
    availableModels.value = await canvasApi.getModels()
  }

  // Helper to set up Tauri event listener for canvas-stream events
  // Returns unlisten cleanup handle
  async function setupTauriStreamListener(sessionId, handlers) {
    const { listen } = await import('@tauri-apps/api/event')
    const unlisten = await listen('canvas-stream', (event) => {
      const data = event.payload
      // Filter events for this session
      if (data.session_id !== sessionId) return

      if (data.type === 'working_memory_updated') {
        applyWorkingMemoryUpdate(data)
      }
      if (data.type === 'debate_recap_updated') {
        applyDebateRecapUpdate(data)
      }
      if (data.type === 'context_notes') {
        applyContextNotes(data)
      }

      const handler = handlers[data.type]
      if (handler) handler(data)
    })
    return unlisten
  }

  // Free space for a new prompt: under the answer it branches from, or under everything.
  // The block matches streaming.rs: a 400x300 prompt, then 280 wide answers 80 to its
  // right, one every 300 down.
  function placeNewTile(parentPosition, answerCount) {
    const { prompt_tiles: tiles, debates: sessionDebates } = currentSession.value
    const taken = [...tiles, ...tiles.flatMap(tile => Object.values(tile.responses)), ...(sessionDebates || [])]
      .map(node => node.position)
      .filter(Boolean)
    const bottom = position => position.y + (position.height || 200)

    if (!parentPosition) {
      if (taken.length === 0) return undefined
      return { x: 0, y: Math.max(...taken.map(bottom)) + 200, width: 400, height: 300 }
    }

    const x = parentPosition.x
    let y = bottom(parentPosition) + 80
    const isInTheWay = position =>
      position.x < x + 760 && position.x + (position.width || 280) > x &&
      position.y < y + answerCount * 300 && bottom(position) > y
    let blocker
    while ((blocker = taken.find(isInTheWay))) y = bottom(blocker) + 80
    return { x, y, width: 400, height: 300 }
  }

  async function sendPrompt({
    prompt,
    models,
    systemPrompt = null,
    temperature = 0.7,
    parentTileId = null,
    parentModelId = null,
    parentDebateId = null,
    contextMode = 'none',
    twinAnswerMode = 'simulation',
    webSearch = false,
    webSearchMaxResults = DEFAULT_WEB_SEARCH_MAX_RESULTS,
    promptType = 'standard',
    decisionMetadata = null,
    reasoningEffort = 'none',
    twinLlmProvider = null,
    onAccepted = null
  }) {
    if (!currentSession.value) {
      throw new Error('No active session')
    }

    const sessionId = currentSession.value.id

    const parentTile = currentSession.value.prompt_tiles.find(t => t.id === parentTileId)
    const position = placeNewTile(parentTile?.responses[parentModelId]?.position, models.length)

    // This operation's own tile id — the ONLY reliable source is the invoke() return
    // value below (a direct 1:1 RPC response), because tile_created is a broadcast
    // event: every concurrent sendPrompt/addModelToTile/regenerateResponse call shares
    // the same listener stream, so a second operation's tile_created can arrive on
    // this operation's listener too. Until we know our own tile id, any tile-scoped
    // event (chunk/complete/error) is buffered rather than guessed at,
    // then replayed and filtered once the real id is known — this covers events that
    // arrive (as they do in production, since invoke() and events are separate
    // channels) before the invoke() promise itself resolves.
    //
    // NOTE: buffering scopes events across concurrent operations within THIS window
    // only — Tauri's per-window `window.emit()` isolation is load-bearing here, since
    // events emitted for another window's operations never reach this listener.
    let ownTileId = null
    const pendingEvents = []
    // Tile id to its models: the backend may answer with others than we asked for.
    const createdModels = {}
    const tracker = createStreamingTracker()

    try {
      const modelContent = {}
      models.forEach(m => { modelContent[m] = '' })

      const request = {
        prompt,
        prompt_type: promptType,
        models,
        system_prompt: systemPrompt,
        temperature,
        parent_tile_id: parentTileId,
        parent_model_id: parentModelId,
        parent_debate_id: parentDebateId,
        context_mode: contextMode,
        twin_answer_mode: twinAnswerMode,
        twin_llm_provider: twinLlmProvider,
        decision_metadata: decisionMetadata,
        reasoning_effort: normalizeReasoningEffort(reasoningEffort),
        position,
        web_search: webSearch,
        web_search_max_results: webSearchMaxResults
      }

      const applyChunk = (data) => {
        modelContent[data.model_id] = (modelContent[data.model_id] || '') + data.chunk
        updateTileResponseLocal(data.tile_id, data.model_id, modelContent[data.model_id], 'streaming')
      }
      const applyComplete = (data) => {
        updateTileResponseLocal(data.tile_id, data.model_id, modelContent[data.model_id], 'completed', null, data.cost_usd)
        tracker.clear(`${ownTileId}:${data.model_id}`)
      }
      const applyError = (data) => {
        updateTileResponseLocal(data.tile_id, data.model_id, modelContent[data.model_id], 'error', data.error)
        tracker.clear(`${ownTileId}:${data.model_id}`)
      }
      const scopedAppliers = { chunk: applyChunk, complete: applyComplete, error: applyError }

      // Set up event listener BEFORE calling invoke
      const unlisten = await setupTauriStreamListener(sessionId, {
        tile_created: (data) => {
          if (data.tile) createdModels[data.tile.id] = Object.keys(data.tile.responses)
          // Safe for every concurrent listener: push-if-absent dedupes the tile so N
          // concurrent operations broadcasting to each other's listeners still result
          // in exactly one push per tile, regardless of which operation it belongs to.
          // Origin-session guard: the user may have switched sessions before this arrived.
          if (!currentSession.value || currentSession.value.id !== sessionId) return
          if (data.tile) {
            const exists = currentSession.value.prompt_tiles.some(t => t.id === data.tile.id)
            if (!exists) currentSession.value.prompt_tiles.push(data.tile)
            updateSessionRow(currentSession.value)
          }
        },
        chunk: (data) => {
          if (ownTileId === null) { pendingEvents.push(['chunk', data]); return }
          if (data.tile_id !== ownTileId) return
          applyChunk(data)
        },
        complete: (data) => {
          if (ownTileId === null) { pendingEvents.push(['complete', data]); return }
          if (data.tile_id !== ownTileId) return
          applyComplete(data)
        },
        error: (data) => {
          if (ownTileId === null) { pendingEvents.push(['error', data]); return }
          if (data.tile_id !== ownTileId) return
          applyError(data)
        },
        session_saved: async () => {
          await reconcileSessionSaved(sessionId)
        }
      })

      try {
        // invoke returns tile_id immediately; streaming happens via events
        const tileId = await canvasApi.sendPrompt(sessionId, request)
        ownTileId = tileId
        const answering = createdModels[tileId] || models
        answering.forEach(m => tracker.mark(`${tileId}:${m}`))
        onAccepted?.()

        // Replay anything buffered while we didn't yet know our own tile id, dropping
        // events that turned out to belong to a different concurrent operation.
        pendingEvents.splice(0).forEach(([type, data]) => {
          if (data.tile_id === ownTileId) scopedAppliers[type](data)
        })

        await waitUntil(() => !answering.some(m => streamingModels.value.has(`${tileId}:${m}`)))
        return tileId
      } finally {
        unlisten()
      }
    } catch (err) {
      console.error('Failed to send prompt:', err)
      throw err
    } finally {
      tracker.finalize()
    }
  }

  // No timer: the backend limits how long a model may stay silent, and its last event
  // (complete, error or debate_complete) comes after the save.
  function waitUntil(isDone) {
    return new Promise((resolve) => {
      const check = () => {
        if (isDone()) resolve()
        else setTimeout(check, 100)
      }
      check()
    })
  }

  function updateTileResponseLocal(tileId, modelId, content, status, errorMessage = null, costUsd) {
    if (!currentSession.value) return

    const tile = currentSession.value.prompt_tiles.find(t => t.id === tileId)
    if (tile && tile.responses[modelId]) {
      tile.responses[modelId].content = content
      tile.responses[modelId].status = status
      tile.responses[modelId].error = status === 'error'
        ? (errorMessage || 'Error occurred')
        : null
      if (costUsd !== undefined) tile.responses[modelId].cost_usd = costUsd
    }
  }

  function collectDescendantTileIds(tileId, parentModelId = null) {
    if (!currentSession.value) return new Set()

    const descendants = new Set()
    const queue = currentSession.value.prompt_tiles
      .filter(tile =>
        tile.parent_tile_id === tileId &&
        (parentModelId === null || tile.parent_model_id === parentModelId)
      )
      .map(tile => tile.id)

    while (queue.length > 0) {
      const currentId = queue.shift()
      if (!currentId || descendants.has(currentId)) continue

      descendants.add(currentId)

      const directChildren = currentSession.value.prompt_tiles
        .filter(tile => tile.parent_tile_id === currentId)
        .map(tile => tile.id)

      queue.push(...directChildren)
    }

    return descendants
  }

  function pruneDependentDebates(removedTileIds, deletedResponse = null) {
    if (!currentSession.value) return []

    return currentSession.value.debates.filter(debate => {
      const sourceTileIds = debate.source_tile_ids || []

      if (removedTileIds.size > 0 && sourceTileIds.some(sourceTileId => removedTileIds.has(sourceTileId))) {
        return false
      }

      if (deletedResponse) {
        const usesDeletedResponse = sourceTileIds.includes(deletedResponse.tileId) &&
          (debate.participating_models || []).includes(deletedResponse.modelId)

        if (usesDeletedResponse) {
          return false
        }
      }

      return true
    })
  }

  // Debounce timers for position persistence — optimistic updates are instant,
  // but backend writes (JSON serialize + disk I/O) are debounced to avoid
  // hammering the backend at 60fps during drag operations.
  const _positionTimers = {}

  function _debouncedPersist(key, fn, delay = 150) {
    clearTimeout(_positionTimers[key])
    _positionTimers[key] = setTimeout(fn, delay)
  }

  async function updateTilePosition(tileId, position) {
    if (!currentSession.value) return

    // Optimistic update (instant — keeps UI smooth during drag)
    const tile = currentSession.value.prompt_tiles.find(t => t.id === tileId)
    if (tile) {
      tile.position = { ...tile.position, ...position }
    }

    // Also check debates
    const debate = currentSession.value.debates.find(d => d.id === tileId)
    if (debate) {
      debate.position = { ...debate.position, ...position }
    }

    // Persist to backend (debounced — only writes after drag pauses)
    const sessionId = currentSession.value.id
    _debouncedPersist(`tile:${tileId}`, async () => {
      try {
        await canvasApi.updateTilePosition(sessionId, tileId, position)
      } catch (err) {
        console.error('Failed to update tile position:', err)
      }
    })
  }

  async function updateLLMNodePosition(tileId, modelId, position) {
    if (!currentSession.value) return

    // Optimistic update (instant)
    const tile = currentSession.value.prompt_tiles.find(t => t.id === tileId)
    if (tile && tile.responses[modelId]) {
      tile.responses[modelId].position = { ...tile.responses[modelId].position, ...position }
    }

    // Persist to backend (debounced)
    const sessionId = currentSession.value.id
    _debouncedPersist(`llm:${tileId}:${modelId}`, async () => {
      try {
        await canvasApi.updateLLMNodePosition(sessionId, tileId, modelId, position)
      } catch (err) {
        console.error('Failed to update LLM node position:', err)
      }
    })
  }

  async function autoArrange(positions) {
    if (!currentSession.value) return

    // Optimistic update: apply all positions locally
    for (const [nodeId, position] of Object.entries(positions)) {
      const parts = nodeId.split(':')

      if (parts[0] === 'prompt' && parts.length >= 2) {
        const tileId = parts[1]
        const tile = currentSession.value.prompt_tiles.find(t => t.id === tileId)
        if (tile) {
          tile.position = { ...tile.position, ...position }
        }
      } else if (parts[0] === 'llm' && parts.length >= 3) {
        const tileId = parts[1]
        const modelId = parts.slice(2).join(':')
        const tile = currentSession.value.prompt_tiles.find(t => t.id === tileId)
        if (tile && tile.responses[modelId]) {
          tile.responses[modelId].position = { ...tile.responses[modelId].position, ...position }
        }
      } else if (parts[0] === 'debate' && parts.length >= 2) {
        const debateId = parts[1]
        const debate = currentSession.value.debates.find(d => d.id === debateId)
        if (debate) {
          debate.position = { ...debate.position, ...position }
        }
      }
    }

    // Persist to backend
    try {
      await canvasApi.autoArrange(currentSession.value.id, positions)
    } catch (err) {
      console.error('Failed to auto-arrange nodes:', err)
    }
  }

  // Same rule as the backend: a branch memory goes away with its tile or response,
  // and with the answer it was built from.
  function pruneBranchMemories(removedTileIds, removedKey = null) {
    return Object.fromEntries(
      Object.entries(currentSession.value.branch_memories || {}).filter(
        ([key]) => key !== removedKey && !removedTileIds.has(key.split('::')[0])
      )
    )
  }

  async function deleteTile(tileId) {
    if (!currentSession.value) return

    const sessionId = currentSession.value.id
    try {
      await canvasApi.deleteTile(sessionId, tileId)
    } catch (err) {
      console.error('Failed to delete tile:', err)
      throw err
    }
    if (currentSession.value?.id !== sessionId) return

    const tileIdsToRemove = collectDescendantTileIds(tileId)

    if (currentSession.value.prompt_tiles.some(tile => tile.id === tileId)) {
      tileIdsToRemove.add(tileId)
    }

    currentSession.value.prompt_tiles = currentSession.value.prompt_tiles.filter(
      tile => !tileIdsToRemove.has(tile.id)
    )
    currentSession.value.debates = pruneDependentDebates(tileIdsToRemove).filter(
      debate => debate.id !== tileId
    )
    currentSession.value.branch_memories = pruneBranchMemories(tileIdsToRemove)
    updateSessionRow(currentSession.value)
  }

  async function deleteResponse(tileId, modelId) {
    if (!currentSession.value) return

    const sessionId = currentSession.value.id
    try {
      await canvasApi.deleteResponse(sessionId, tileId, modelId)
    } catch (err) {
      console.error('Failed to delete response:', err)
      throw err
    }
    if (currentSession.value?.id !== sessionId) return

    const tile = currentSession.value.prompt_tiles.find(t => t.id === tileId)
    if (!tile) return

    const tileIdsToRemove = collectDescendantTileIds(tileId, modelId)

    delete tile.responses[modelId]
    tile.models = tile.models.filter(model => model !== modelId)
    currentSession.value.prompt_tiles = currentSession.value.prompt_tiles.filter(
      promptTile => !tileIdsToRemove.has(promptTile.id)
    )
    currentSession.value.debates = pruneDependentDebates(tileIdsToRemove, { tileId, modelId })
    currentSession.value.branch_memories = pruneBranchMemories(tileIdsToRemove, branchMemoryKey(tileId, modelId))
  }

  // Takes the session id because currentSession can already be the next session.
  async function updateViewport(sessionId, viewport) {
    if (currentSession.value?.id === sessionId) currentSession.value.viewport = viewport

    _debouncedPersist(`viewport:${sessionId}`, async () => {
      try {
        await canvasApi.updateViewport(sessionId, viewport)
      } catch (err) {
        console.error('Failed to update viewport:', err)
      }
    })
  }

  // Handlers for ONE debate's stream. Callers must feed them only that debate's events
  // (concurrent debates share the session listener stream). Model streaming keys are
  // plain model ids, so `tracker` gives this debate exactly one decrement per mark.
  function createDebateStreamHandlers(sessionId, participatingModels, tracker, onRoundStart, onDone) {
    return {
      round_start: (data) => {
        onRoundStart(data)
        participatingModels.forEach(m => tracker.mark(m))
      },
      // Turn-taking debates: one speaker holds the floor at a time.
      debate_turn_start: (data) => {
        tracker.mark(data.model_id)
        const state = debateStreamingContent.value[data.debate_id]
        if (state && state.currentRound === data.round_number) {
          state.speaking = data.model_id
          state.moderating = false
          if (!(data.model_id in state.models)) state.models[data.model_id] = ''
        }
      },
      debate_moderating: (data) => {
        const state = debateStreamingContent.value[data.debate_id]
        if (state) {
          state.moderating = true
          state.speaking = null
        } else {
          debateStreamingContent.value[data.debate_id] = {
            currentRound: data.round_number,
            models: {},
            completedRounds: [],
            moderating: true,
            speaking: null
          }
        }
      },
      debate_updated: (data) => {
        applyDebateUpdate(data.debate)
        const state = debateStreamingContent.value[data.debate_id]
        if (state) {
          state.moderating = false
          // Once a round is saved, show the saved copy instead of the streamed one.
          if ((data.debate?.rounds || []).some(r => r.round_number === state.currentRound)) {
            state.models = {}
            state.speaking = null
          }
        }
      },
      debate_chunk: (data) => {
        const state = debateStreamingContent.value[data.debate_id]
        if (state && state.currentRound === data.round_number) {
          state.models[data.model_id] = (state.models[data.model_id] || '') + data.chunk
        }
      },
      model_complete: (data) => {
        tracker.clear(data.model_id)
      },
      debate_error: (data) => {
        console.error(`Debate error for ${data.model_id}:`, data.error)
        tracker.clear(data.model_id)
      },
      debate_complete: async (data) => {
        // Snapshot final round if it has content
        const state = debateStreamingContent.value[data.debate_id]
        if (state && Object.keys(state.models).length > 0) {
          state.completedRounds.push({
            round_number: state.currentRound,
            models: { ...state.models }
          })
        }
        delete debateStreamingContent.value[data.debate_id]
        await reconcileSessionSaved(sessionId, data.debate_id)
        onDone()
      }
    }
  }

  async function startDebate(tileIds, participatingModels, maxRounds = DEFAULT_DEBATE_MAX_ROUNDS) {
    if (!currentSession.value) {
      throw new Error('No active session')
    }

    const sessionId = currentSession.value.id

    // Same ownership rule as sendPrompt: our debate id is only known from the invoke()
    // return; debate-scoped events arriving before it are buffered, then replayed and
    // filtered, so a concurrent debate's events never touch this one's state.
    let ownDebateId = null
    let done = false
    const pendingEvents = []
    const tracker = createStreamingTracker()
    participatingModels.forEach(m => tracker.mark(m))

    try {
      const reasoningEffort = maxReasoningEffort(
        tileIds.map(tileId => currentSession.value.prompt_tiles.find(tile => tile.id === tileId)?.reasoning_effort)
      )
      const request = {
        source_tile_ids: tileIds,
        participating_models: participatingModels,
        max_rounds: maxRounds,
        reasoning_effort: reasoningEffort
      }

      const own = createDebateStreamHandlers(sessionId, participatingModels, tracker, (data) => {
        const existing = debateStreamingContent.value[data.debate_id]
        if (existing && Object.keys(existing.models).length > 0) {
          // Snapshot current round into completedRounds
          existing.completedRounds.push({
            round_number: existing.currentRound,
            models: { ...existing.models }
          })
        }
        debateStreamingContent.value[data.debate_id] = {
          ...(existing || {}),
          currentRound: data.round_number,
          models: {},
          completedRounds: existing?.completedRounds || [],
          moderating: false,
          speaking: null
        }
      }, () => { done = true })

      const handlers = {
        debate_created: (data) => {
          // Origin-session guard + push-if-absent (every concurrent listener sees this).
          if (!currentSession.value || currentSession.value.id !== sessionId || !data.debate) return
          if (!currentSession.value.debates.some(d => d.id === data.debate.id)) {
            currentSession.value.debates.push(data.debate)
          }
        }
      }
      for (const [type, apply] of Object.entries(own)) {
        handlers[type] = (data) => {
          if (ownDebateId === null) { pendingEvents.push([type, data]); return }
          if (data.debate_id === ownDebateId) apply(data)
        }
      }

      const unlisten = await setupTauriStreamListener(sessionId, handlers)

      try {
        const debateId = await canvasApi.startDebate(sessionId, request)
        ownDebateId = debateId
        pendingEvents.splice(0).forEach(([type, data]) => {
          if (data.debate_id === ownDebateId) own[type](data)
        })
        // Wait for debate_complete (the real end signal), not model_complete
        await waitUntil(() => done)
        return debateId
      } finally {
        unlisten()
      }
    } catch (err) {
      console.error('Failed to start debate:', err)
      throw err
    } finally {
      tracker.finalize()
    }
  }

  async function continueDebate(debateId, prompt) {
    if (!currentSession.value) {
      throw new Error('No active session')
    }

    if (!prompt || !prompt.trim()) {
      throw new Error('Enter a prompt to continue the debate.')
    }

    const sessionId = currentSession.value.id
    const debate = currentSession.value.debates.find(d => d.id === debateId)
    if (!debate) {
      throw new Error('Debate not found')
    }

    const participatingModels = debate.participating_models
    let done = false
    const tracker = createStreamingTracker()
    participatingModels.forEach(m => tracker.mark(m))

    try {
      const request = {
        prompt,
        reasoning_effort: normalizeReasoningEffort(debate.reasoning_effort)
      }

      const own = createDebateStreamHandlers(sessionId, participatingModels, tracker, (data) => {
        debateStreamingContent.value[debateId] = {
          currentRound: data.round_number,
          models: {},
          completedRounds: [],
          moderating: false,
          speaking: null
        }
      }, () => { done = true })
      const handlers = {}
      for (const [type, apply] of Object.entries(own)) {
        handlers[type] = (data) => { if (data.debate_id === debateId) apply(data) }
      }

      const unlisten = await setupTauriStreamListener(sessionId, handlers)

      try {
        await canvasApi.continueDebate(sessionId, debateId, request)
        await waitUntil(() => done)
      } finally {
        unlisten()
      }
    } finally {
      tracker.finalize()
    }
  }

  async function saveAsNote() {
    if (!currentSession.value) {
      throw new Error('No active session')
    }

    try {
      return await canvasApi.exportToNote(currentSession.value.id)
    } catch (err) {
      console.error('Failed to export canvas to note:', err)
      throw err
    }
  }

  // Add new models to an existing tile (same prompt, different models)
  async function addModelToTile(tileId, newModelIds) {
    if (!currentSession.value) {
      throw new Error('No active session')
    }

    const tile = currentSession.value.prompt_tiles.find(t => t.id === tileId)
    if (!tile) {
      throw new Error('Tile not found')
    }

    const sessionId = currentSession.value.id

    // tileId is known synchronously (an existing tile), so streaming keys can be
    // marked immediately — no need to learn ownership asynchronously like sendPrompt.
    const tracker = createStreamingTracker()
    newModelIds.forEach(m => tracker.mark(`${tileId}:${m}`))

    try {
      const modelContent = {}
      newModelIds.forEach(m => { modelContent[m] = '' })

      const request = { model_ids: newModelIds }

      const unlisten = await setupTauriStreamListener(sessionId, {
        models_added: (data) => {
          if (data.tile_id !== tileId) return
          const targetTile = currentSession.value?.prompt_tiles.find(t => t.id === data.tile_id)
          if (targetTile) {
            for (const [modelId, response] of Object.entries(data.responses)) {
              targetTile.responses[modelId] = response
            }
          }
        },
        chunk: (data) => {
          if (data.tile_id !== tileId || !newModelIds.includes(data.model_id)) return
          modelContent[data.model_id] = (modelContent[data.model_id] || '') + data.chunk
          updateTileResponseLocal(tileId, data.model_id, modelContent[data.model_id], 'streaming')
        },
        complete: (data) => {
          if (data.tile_id !== tileId || !newModelIds.includes(data.model_id)) return
          updateTileResponseLocal(tileId, data.model_id, modelContent[data.model_id], 'completed', null, data.cost_usd)
          tracker.clear(`${tileId}:${data.model_id}`)
        },
        error: (data) => {
          if (data.tile_id !== tileId || !newModelIds.includes(data.model_id)) return
          updateTileResponseLocal(tileId, data.model_id, modelContent[data.model_id], 'error', data.error)
          tracker.clear(`${tileId}:${data.model_id}`)
        },
        session_saved: async () => {
          await reconcileSessionSaved(sessionId)
        }
      })

      try {
        await canvasApi.addModelsToTile(sessionId, tileId, request)
        await waitUntil(() => !newModelIds.some(m => streamingModels.value.has(`${tileId}:${m}`)))
      } finally {
        unlisten()
      }
    } catch (err) {
      console.error('Failed to add models to tile:', err)
      throw err
    } finally {
      tracker.finalize()
    }
  }

  // Regenerate response for a specific model
  async function regenerateResponse(tileId, modelId) {
    if (!currentSession.value) {
      throw new Error('No active session')
    }

    const tile = currentSession.value.prompt_tiles.find(t => t.id === tileId)
    if (!tile || !tile.responses[modelId]) {
      throw new Error('Response not found')
    }

    const sessionId = currentSession.value.id

    // tileId is known synchronously (an existing tile), so the streaming key can be
    // marked immediately.
    const streamingKey = `${tileId}:${modelId}`
    const tracker = createStreamingTracker()
    tracker.mark(streamingKey)

    const { content: oldContent, status: oldStatus, error: oldError, cost_usd: oldCost } = tile.responses[modelId]
    updateTileResponseLocal(tileId, modelId, '', 'streaming')

    try {
      let content = ''
      let failure = null

      const unlisten = await setupTauriStreamListener(sessionId, {
        chunk: (data) => {
          if (data.tile_id !== tileId || data.model_id !== modelId) return
          content += data.chunk
          updateTileResponseLocal(tileId, modelId, content, 'streaming')
        },
        complete: (data) => {
          if (data.tile_id !== tileId || data.model_id !== modelId) return
          updateTileResponseLocal(tileId, modelId, content, 'completed', null, data.cost_usd)
          if (currentSession.value?.id === sessionId) {
            currentSession.value.branch_memories = pruneBranchMemories(
              collectDescendantTileIds(tileId, modelId), branchMemoryKey(tileId, modelId)
            )
          }
          tracker.clear(streamingKey)
        },
        error: (data) => {
          if (data.tile_id !== tileId || data.model_id !== modelId) return
          failure = new Error(data.error)
          tracker.clear(streamingKey)
        },
        session_saved: async () => {
          await reconcileSessionSaved(sessionId)
        }
      })

      try {
        await canvasApi.regenerateResponse(sessionId, tileId, modelId)
        await waitUntil(() => !streamingModels.value.has(streamingKey))
        if (failure) throw failure
      } finally {
        unlisten()
      }
    } catch (err) {
      updateTileResponseLocal(tileId, modelId, oldContent, oldStatus, oldError, oldCost)
      console.error('Failed to regenerate response:', err)
      throw err
    } finally {
      tracker.finalize()
    }
  }

  // Update pinned note IDs for the current session
  async function updatePinnedNotes(noteIds) {
    if (!currentSession.value) return
    const sessionId = currentSession.value.id
    await canvasApi.update(sessionId, { pinned_note_ids: noteIds })
    if (currentSession.value?.id === sessionId) currentSession.value.pinned_note_ids = noteIds
  }

  async function thinkHarderFromResponse(parentTileId, parentModelId, options = {}) {
    const webSearch = options.webSearch ?? true
    const webSearchMaxResults = webSearch
      ? THINK_HARDER_WEB_SEARCH_MAX_RESULTS
      : DEFAULT_WEB_SEARCH_MAX_RESULTS

    const parentTile = currentSession.value?.prompt_tiles.find(tile => tile.id === parentTileId)
    const reasoningEffort = maxReasoningEffort([parentTile?.reasoning_effort, 'high'])

    return sendPrompt({
      prompt: THINK_HARDER_PROMPT,
      models: [parentModelId],
      systemPrompt: THINK_HARDER_SYSTEM_PROMPT,
      temperature: 0.3,
      parentTileId,
      parentModelId,
      contextMode: 'full_history',
      twinAnswerMode: 'advisor',
      webSearch,
      webSearchMaxResults,
      reasoningEffort
    })
  }

  async function recordCanvasFeedback(request) {
    if (!currentSession.value) {
      throw new Error('No active session')
    }

    return twinApi.recordCanvasFeedback(currentSession.value.id, request)
  }

  async function recordPreferenceFeedback(tileId, modelId, feedbackType, rationale = null, content = null) {
    return recordCanvasFeedback({
      feedback_type: feedbackType,
      response: {
        tile_id: tileId,
        model_id: modelId
      },
      rationale,
      content
    })
  }

  async function recordSelectionRanking(responseRefs, rationale = null, content = null) {
    return recordCanvasFeedback({
      feedback_type: 'ranking',
      ranked_responses: responseRefs,
      rationale,
      content
    })
  }

  async function recordCorrectionFeedback(tileId, modelId, content, rationale = null) {
    return recordCanvasFeedback({
      feedback_type: 'correction',
      response: {
        tile_id: tileId,
        model_id: modelId
      },
      kind: 'fact',
      content,
      rationale,
      confidence: 0.85
    })
  }

  async function captureInsight(kind, content, options = {}) {
    return recordCanvasFeedback({
      feedback_type: 'insight',
      kind,
      content,
      rationale: options.rationale ?? null,
      response: options.response ?? null,
      confidence: options.confidence ?? 0.8
    })
  }

  async function exportTwinData(request = {}) {
    return twinApi.exportData(request)
  }

  return {
    // State
    sessions,
    currentSession,
    availableModels,
    loading,
    sessionLoadFailed,
    streamingModels,
    debateStreamingContent,
    // Getters
    promptTiles,
    debates,
    hasSession,
    // Actions
    loadSessions,
    loadSession,
    createSession,
    deleteSession,
    loadModels,
    applyWorkingMemoryUpdate,
    sendPrompt,
    updateTilePosition,
    updateLLMNodePosition,
    autoArrange,
    deleteTile,
    deleteResponse,
    updateViewport,
    startDebate,
    continueDebate,
    recordDebateVerdict,
    saveAsNote,
    thinkHarderFromResponse,
    addModelToTile,
    regenerateResponse,
    updatePinnedNotes,
    recordPreferenceFeedback,
    recordSelectionRanking,
    recordCorrectionFeedback,
    captureInsight,
    exportTwinData
  }
})
