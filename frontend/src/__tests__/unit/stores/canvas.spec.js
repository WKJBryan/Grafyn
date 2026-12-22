import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { useCanvasStore, THINK_HARDER_PROMPT, THINK_HARDER_WEB_SEARCH_MAX_RESULTS, resolveToolbarMemory } from '@/stores/canvas'
import * as apiClient from '@/api/client'

const listenMock = vi.fn()
const unlistenMock = vi.fn()

vi.mock('@tauri-apps/api/event', () => ({
  listen: listenMock,
}))

describe('Canvas Store', () => {
  it('keeps the provider-reported cost when a streamed response completes', async () => {
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      streamHandler({ payload: { session_id: 'session-1', type: 'tile_created', tile: {
        id: 'tile-1', responses: { 'openai/gpt-4': { content: '', status: 'pending' } }
      } } })
      streamHandler({ payload: { session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'openai/gpt-4', cost_usd: 0.002341 } })
      return 'tile-1'
    })

    const store = useCanvasStore()
    store.currentSession = { id: 'session-1', prompt_tiles: [], debates: [] }
    await store.sendPrompt({ prompt: 'Hello', models: ['openai/gpt-4'] })

    expect(store.currentSession.prompt_tiles[0].responses['openai/gpt-4'].cost_usd).toBe(0.002341)
  })

  beforeEach(() => {
    setActivePinia(createPinia())
    vi.clearAllMocks()
    listenMock.mockResolvedValue(unlistenMock)
  })

  it('sendPrompt waits for the models the backend chose, not the ones it asked for', async () => {
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      streamHandler({ payload: { session_id: 'session-1', type: 'tile_created', tile: {
        id: 'tile-1', responses: { 'llama3.1:8b': { content: '', status: 'pending' } }
      } } })
      streamHandler({ payload: { session_id: 'session-1', type: 'chunk', tile_id: 'tile-1', model_id: 'llama3.1:8b', chunk: 'Hi' } })
      streamHandler({ payload: { session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'llama3.1:8b' } })
      return 'tile-1'
    })

    const store = useCanvasStore()
    store.currentSession = { id: 'session-1', prompt_tiles: [], debates: [] }
    await store.sendPrompt({ prompt: 'Hello', models: ['openai/gpt-4o'] })

    expect(store.streamingModels.size).toBe(0)
    expect(store.currentSession.prompt_tiles[0].responses['llama3.1:8b'].content).toBe('Hi')
  }, 1000)

  it('thinkHarderFromResponse creates a same-model full-history request with deeper defaults and no max token cap', async () => {
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })

    const sendPromptSpy = vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      streamHandler({
        payload: {
          session_id: 'session-1',
          type: 'complete',
          tile_id: 'child-tile',
          model_id: 'openai/gpt-4'
        }
      })
      return 'child-tile'
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [
        {
          id: 'tile-1',
          prompt: 'Fast answer prompt',
          reasoning_effort: 'minimal',
          responses: {
            'openai/gpt-4': {
              content: 'Fast answer',
              status: 'completed',
              position: { x: 10, y: 20, width: 280, height: 200 }
            }
          }
        }
      ],
      debates: []
    }

    await store.thinkHarderFromResponse('tile-1', 'openai/gpt-4', { webSearch: true })

    expect(sendPromptSpy).toHaveBeenCalledWith('session-1', expect.objectContaining({
      prompt: THINK_HARDER_PROMPT,
      models: ['openai/gpt-4'],
      parent_tile_id: 'tile-1',
      parent_model_id: 'openai/gpt-4',
      context_mode: 'full_history',
      temperature: 0.3,
      reasoning_effort: 'high',
      web_search: true,
      web_search_max_results: THINK_HARDER_WEB_SEARCH_MAX_RESULTS,
      system_prompt: expect.stringContaining('Verify factual claims')
    }))
    expect(sendPromptSpy.mock.calls[0][1]).not.toHaveProperty('max_tokens')
  })

  it('a failed model list and a failed session list each reject with their own error', async () => {
    vi.spyOn(apiClient.canvas, 'getModels').mockRejectedValue(new Error('OpenRouter unreachable'))
    vi.spyOn(apiClient.canvas, 'list').mockRejectedValue(new Error('file is locked'))

    const store = useCanvasStore()
    const results = await Promise.allSettled([store.loadModels(), store.loadSessions()])

    expect(results.map(result => result.reason?.message)).toEqual(['OpenRouter unreachable', 'file is locked'])
    expect(store.availableModels).toEqual([])
    expect(store.loading).toBe(false)
  })

  it('sendPrompt includes reasoning effort and omits max_tokens for normal prompts', async () => {
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })

    const sendPromptSpy = vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async (_sessionId, _request) => {
      streamHandler({
        payload: {
          session_id: 'session-1',
          type: 'complete',
          tile_id: 'tile-1',
          model_id: 'openai/gpt-4'
        }
      })
      return 'tile-1'
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: []
    }

    await store.sendPrompt({
      prompt: 'Hello',
      models: ['openai/gpt-4'],
      contextMode: 'knowledge_search',
      twinAnswerMode: 'advisor',
      reasoningEffort: 'medium'
    })

    expect(sendPromptSpy).toHaveBeenCalledWith('session-1', expect.objectContaining({
      prompt: 'Hello',
      models: ['openai/gpt-4'],
      temperature: 0.7,
      reasoning_effort: 'medium',
      context_mode: 'knowledge_search',
      web_search: false,
      web_search_max_results: 5
    }))
    expect(sendPromptSpy.mock.calls[0][1]).not.toHaveProperty('max_tokens')
  })

  it('startDebate inherits the highest source tile reasoning effort', async () => {
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({
      id: 'session-1',
      prompt_tiles: [],
      debates: [{ id: 'debate-1', reasoning_effort: 'high' }]
    })

    const startDebateSpy = vi.spyOn(apiClient.canvas, 'startDebate').mockImplementation(async () => {
      streamHandler({
        payload: {
          session_id: 'session-1',
          type: 'debate_complete',
          debate_id: 'debate-1'
        }
      })
      return 'debate-1'
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [
        { id: 'tile-low', reasoning_effort: 'low', responses: {} },
        { id: 'tile-high', reasoning_effort: 'high', responses: {} }
      ],
      debates: []
    }

    await store.startDebate(['tile-low', 'tile-high'], ['openai/gpt-4'], 3)

    expect(startDebateSpy).toHaveBeenCalledWith('session-1', expect.objectContaining({
      source_tile_ids: ['tile-low', 'tile-high'],
      reasoning_effort: 'high'
    }))
  })

  it('tracks the speaker and moderator through a turn-taking debate', async () => {
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({
      id: 'session-1',
      prompt_tiles: [],
      debates: [{ id: 'debate-1', reasoning_effort: 'none', status: 'completed' }]
    })
    vi.spyOn(apiClient.canvas, 'startDebate').mockResolvedValue('debate-1')

    const store = useCanvasStore()
    store.currentSession = { id: 'session-1', prompt_tiles: [], debates: [] }
    const emit = (payload) => streamHandler({ payload: { session_id: 'session-1', debate_id: 'debate-1', ...payload } })

    const running = store.startDebate(['tile-1'], ['a/one', 'b/two'])
    await flushPromises()

    emit({ type: 'debate_created', debate: { id: 'debate-1', rounds: [], position: { x: 1, y: 2 } } })
    emit({ type: 'debate_moderating', round_number: 0 })
    expect(store.debateStreamingContent['debate-1'].moderating).toBe(true)

    const stances = [
      { model_id: 'a/one', model_name: 'one', stance: 'Move', opening_stance: 'Move', status: 'active' },
      { model_id: 'b/two', model_name: 'two', stance: 'Stay', opening_stance: 'Stay', status: 'active' }
    ]
    emit({ type: 'debate_updated', debate: { id: 'debate-1', question: 'Move?', stances, rounds: [], position: { x: 9, y: 9 } } })
    expect(store.debates[0].question).toBe('Move?')
    // A drag in progress keeps its local position.
    expect(store.debates[0].position).toEqual({ x: 1, y: 2 })

    emit({ type: 'round_start', round_number: 1 })
    emit({ type: 'debate_turn_start', model_id: 'b/two', round_number: 1 })
    emit({ type: 'debate_chunk', model_id: 'b/two', round_number: 1, chunk: 'You said "rent is fine".' })
    const live = store.debateStreamingContent['debate-1']
    expect(live.speaking).toBe('b/two')
    expect(live.moderating).toBe(false)
    expect(live.models['b/two']).toContain('rent is fine')

    emit({
      type: 'debate_updated',
      debate: {
        id: 'debate-1',
        stances,
        rounds: [{ round_number: 1, responses: [{ model_id: 'b/two', content: 'You said "rent is fine".' }] }]
      }
    })
    expect(store.debateStreamingContent['debate-1'].models).toEqual({})
    expect(store.debates[0].rounds).toHaveLength(1)

    emit({ type: 'debate_complete' })
    await running
    expect(store.debateStreamingContent['debate-1']).toBeUndefined()
  })

  it('recordDebateVerdict sends the pick and stores the returned debate', async () => {
    const verdictSpy = vi.spyOn(apiClient.canvas, 'recordDebateVerdict').mockResolvedValue({
      id: 'debate-1',
      status: 'completed',
      verdict: { winner_model_id: 'a/one', winner_stance: 'Move', rationale: 'Growth' }
    })
    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: [{ id: 'debate-1', status: 'completed', position: { x: 3, y: 4 } }]
    }

    await store.recordDebateVerdict('debate-1', 'a/one', '  Growth  ')

    expect(verdictSpy).toHaveBeenCalledWith('session-1', 'debate-1', {
      winner_model_id: 'a/one',
      rationale: 'Growth'
    })
    expect(store.debates[0].verdict.winner_stance).toBe('Move')
    expect(store.debates[0].position).toEqual({ x: 3, y: 4 })
  })

  it('continueDebate reuses stored debate reasoning effort', async () => {
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({
      id: 'session-1',
      prompt_tiles: [],
      debates: [{ id: 'debate-1', reasoning_effort: 'xhigh' }]
    })

    const continueDebateSpy = vi.spyOn(apiClient.canvas, 'continueDebate').mockImplementation(async () => {
      streamHandler({
        payload: {
          session_id: 'session-1',
          type: 'debate_complete',
          debate_id: 'debate-1'
        }
      })
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: [
        {
          id: 'debate-1',
          participating_models: ['openai/gpt-4'],
          reasoning_effort: 'xhigh'
        }
      ]
    }

    await store.continueDebate('debate-1', 'Continue')

    expect(continueDebateSpy).toHaveBeenCalledWith('session-1', 'debate-1', {
      prompt: 'Continue',
      reasoning_effort: 'xhigh'
    })
  })

  it('continueDebate rejects a blank prompt with a user-visible error and never calls the API', async () => {
    const continueDebateSpy = vi.spyOn(apiClient.canvas, 'continueDebate')

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: [
        { id: 'debate-1', participating_models: ['openai/gpt-4'], reasoning_effort: 'high' }
      ]
    }

    await expect(store.continueDebate('debate-1', '   ')).rejects.toThrow(/prompt/i)
    expect(continueDebateSpy).not.toHaveBeenCalled()

    await expect(store.continueDebate('debate-1', undefined)).rejects.toThrow(/prompt/i)
    expect(continueDebateSpy).not.toHaveBeenCalled()
  })

  it('sendPrompt includes twin answer mode for Twin Mode', async () => {
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })

    const sendPromptSpy = vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      streamHandler({
        payload: {
          session_id: 'session-1',
          type: 'complete',
          tile_id: 'tile-1',
          model_id: 'openai/gpt-4'
        }
      })
      return 'tile-1'
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: []
    }

    await store.sendPrompt({
      prompt: 'What would my twin consider?',
      models: ['openai/gpt-4'],
      contextMode: 'twin',
      twinAnswerMode: 'simulation'
    })

    expect(sendPromptSpy).toHaveBeenCalledWith('session-1', expect.objectContaining({
      context_mode: 'twin',
      twin_answer_mode: 'simulation',
      twin_llm_provider: null
    }))
    expect(sendPromptSpy.mock.calls[0][1]).not.toHaveProperty('twin_context_policy')
  })

  it('sendPrompt includes prompt-level twin provider override', async () => {
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })

    const sendPromptSpy = vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      streamHandler({
        payload: {
          session_id: 'session-1',
          type: 'complete',
          tile_id: 'tile-1',
          model_id: 'openai/gpt-4'
        }
      })
      return 'tile-1'
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: []
    }

    await store.sendPrompt({
      prompt: 'What would my twin consider?',
      models: ['openai/gpt-4'],
      contextMode: 'twin',
      twinAnswerMode: 'advisor',
      twinLlmProvider: 'ollama'
    })

    expect(sendPromptSpy).toHaveBeenCalledWith('session-1', expect.objectContaining({
      context_mode: 'twin',
      twin_llm_provider: 'ollama'
    }))
  })

  it('sendPrompt includes Decision Mirror type and metadata', async () => {
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })

    const sendPromptSpy = vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      streamHandler({
        payload: {
          session_id: 'session-1',
          type: 'complete',
          tile_id: 'tile-1',
          model_id: 'openai/gpt-4'
        }
      })
      return 'tile-1'
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: []
    }

    const decisionMetadata = {
      decision: 'Should we build Decision Mirror?',
      options: ['Decision Mirror', 'Topology'],
      stakes: 'Product direction'
    }

    await store.sendPrompt({
      prompt: 'Should we build Decision Mirror?',
      models: ['openai/gpt-4'],
      temperature: 0.4,
      contextMode: 'twin',
      twinAnswerMode: 'advisor',
      promptType: 'decision',
      decisionMetadata
    })

    expect(sendPromptSpy).toHaveBeenCalledWith('session-1', expect.objectContaining({
      prompt_type: 'decision',
      decision_metadata: decisionMetadata,
      context_mode: 'twin',
      twin_answer_mode: 'advisor'
    }))
  })

  it.each([
    ['the call is rejected', async () => { throw 'rate limit exceeded' }],
    ['the stream ends in an error', async (emit) => {
      emit({ type: 'chunk', chunk: 'Half an ans' })
      emit({ type: 'error', error: 'rate limit exceeded' })
    }]
  ])('regenerateResponse keeps the old answer when %s', async (_case, fail) => {
    const broadcast = captureBroadcast()
    const regenerateSpy = vi.spyOn(apiClient.canvas, 'regenerateResponse').mockImplementation(
      () => fail(event => broadcast({ session_id: 'session-1', tile_id: 'tile-1', model_id: 'openai/gpt-4', ...event }))
    )

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [
        {
          id: 'tile-1',
          prompt: 'Hello',
          responses: {
            'openai/gpt-4': {
              status: 'completed',
              content: 'Previous response',
              cost_usd: 0.002,
              position: { x: 0, y: 0, width: 280, height: 200 }
            }
          }
        }
      ],
      debates: []
    }

    const failure = await store.regenerateResponse('tile-1', 'openai/gpt-4').catch(err => err)

    expect(failure.message || failure).toBe('rate limit exceeded')
    expect(regenerateSpy).toHaveBeenCalledWith('session-1', 'tile-1', 'openai/gpt-4')
    const response = store.currentSession.prompt_tiles[0].responses['openai/gpt-4']
    expect(response).toMatchObject({ status: 'completed', content: 'Previous response', cost_usd: 0.002 })
    expect(response.error).toBeFalsy()
    expect(store.streamingModels.size).toBe(0)
  })

  it('sendPrompt stores empty model completions as an error response', async () => {
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })

    vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      streamHandler({
        payload: {
          session_id: 'session-1',
          type: 'tile_created',
          tile: {
            id: 'tile-1',
            prompt: 'Hello',
            responses: {
              'openai/gpt-4': {
                status: 'pending',
                content: '',
                position: { x: 0, y: 0, width: 280, height: 200 }
              }
            }
          }
        }
      })
      streamHandler({
        payload: {
          session_id: 'session-1',
          type: 'error',
          tile_id: 'tile-1',
          model_id: 'openai/gpt-4',
          error: 'No response returned from model'
        }
      })
      return 'tile-1'
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: []
    }

    await store.sendPrompt({ prompt: 'Hello', models: ['openai/gpt-4'] })

    expect(store.currentSession.prompt_tiles[0].responses['openai/gpt-4']).toMatchObject({
      status: 'error',
      content: '',
      error: 'No response returned from model'
    })
  })

  it('scopes concurrent sendPrompt streams per tile so same-model interleaved chunks do not cross-contaminate', async () => {
    // Simulates the real Tauri behavior: every setupTauriStreamListener() call registers
    // its own listener, and ALL listeners receive every canvas-stream event for the session.
    const handlers = []
    listenMock.mockImplementation(async (_eventName, handler) => {
      handlers.push(handler)
      return unlistenMock
    })

    function broadcast(payload) {
      // Iterate a snapshot since a handler's own unlisten() (invoked from inside a
      // handler-triggered callback) must not mutate the array mid-broadcast.
      handlers.slice().forEach(handler => handler({ payload }))
    }

    let resolveA
    let resolveB
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async (_sessionId, request) => {
      if (request.prompt === 'Prompt A') {
        return new Promise(resolve => { resolveA = resolve })
      }
      return new Promise(resolve => { resolveB = resolve })
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: []
    }

    const promiseA = store.sendPrompt({ prompt: 'Prompt A', models: ['shared-model'] })
    await flushPromises()
    const promiseB = store.sendPrompt({ prompt: 'Prompt B', models: ['shared-model'] })
    await flushPromises()

    expect(handlers.length).toBe(2)

    // tile_created is broadcast to BOTH listeners (this is what causes duplicate-tile
    // pushes today if the push isn't deduped by tile id).
    broadcast({
      session_id: 'session-1',
      type: 'tile_created',
      tile: {
        id: 'tile-A',
        prompt: 'Prompt A',
        responses: {
          'shared-model': { status: 'pending', content: '', position: { x: 0, y: 0, width: 280, height: 200 } }
        }
      }
    })
    broadcast({
      session_id: 'session-1',
      type: 'tile_created',
      tile: {
        id: 'tile-B',
        prompt: 'Prompt B',
        responses: {
          'shared-model': { status: 'pending', content: '', position: { x: 0, y: 300, width: 280, height: 200 } }
        }
      }
    })

    resolveA('tile-A')
    resolveB('tile-B')
    await flushPromises()

    // Interleave chunk events for both tiles under the SAME model id.
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-A', model_id: 'shared-model', chunk: 'Hello ' })
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-B', model_id: 'shared-model', chunk: 'World ' })
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-A', model_id: 'shared-model', chunk: 'from A' })
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-B', model_id: 'shared-model', chunk: 'from B' })
    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-A', model_id: 'shared-model' })
    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-B', model_id: 'shared-model' })

    await Promise.all([promiseA, promiseB])

    const tiles = store.currentSession.prompt_tiles
    expect(tiles.map(t => t.id).sort()).toEqual(['tile-A', 'tile-B'])

    const tileA = tiles.find(t => t.id === 'tile-A')
    const tileB = tiles.find(t => t.id === 'tile-B')
    expect(tileA.responses['shared-model'].content).toBe('Hello from A')
    expect(tileB.responses['shared-model'].content).toBe('World from B')
    expect(tileA.responses['shared-model'].status).toBe('completed')
    expect(tileB.responses['shared-model'].status).toBe('completed')

    // No streaming keys should remain — single-ownership decrement, no double-decrement leak.
    expect(store.streamingModels.size).toBe(0)
  })

  it('buffers stream events arriving before invoke resolves, then replays own-tile events and drops foreign-tile ones', async () => {
    // Exercises the buffer-replay branch: in production, canvas-stream events and the
    // invoke() promise travel on separate channels, so chunk/complete can arrive BEFORE
    // sendPrompt() resolves with this operation's tile id. Those events must be buffered
    // (not guessed at), then replayed in order once the id is known — and any buffered
    // event belonging to a different tile must be dropped at replay.
    let streamHandler
    listenMock.mockImplementation(async (_eventName, handler) => {
      streamHandler = handler
      return unlistenMock
    })

    function emit(payload) {
      streamHandler({ payload })
    }

    let resolveInvoke
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      return new Promise(resolve => { resolveInvoke = resolve })
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [
        {
          id: 'tile-other',
          prompt: 'Someone else',
          responses: {
            'shared-model': {
              status: 'completed',
              content: 'untouched',
              position: { x: 500, y: 0, width: 280, height: 200 }
            }
          }
        }
      ],
      debates: []
    }

    const promise = store.sendPrompt({ prompt: 'Prompt buffered', models: ['shared-model'] })
    await flushPromises()

    // Invoke has NOT resolved yet — every tile-scoped event below lands in the buffer.
    emit({
      session_id: 'session-1',
      type: 'tile_created',
      tile: {
        id: 'tile-own',
        prompt: 'Prompt buffered',
        responses: {
          'shared-model': { status: 'pending', content: '', position: { x: 0, y: 0, width: 280, height: 200 } }
        }
      }
    })
    emit({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-own', model_id: 'shared-model', chunk: 'first ' })
    // Foreign-tile chunk interleaved into the buffer — must be dropped at replay, not
    // appended to this operation's modelContent nor written into tile-other.
    emit({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-other', model_id: 'shared-model', chunk: 'INTRUDER' })
    emit({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-own', model_id: 'shared-model', chunk: 'second' })
    emit({ session_id: 'session-1', type: 'complete', tile_id: 'tile-own', model_id: 'shared-model' })

    // Nothing applied yet: replay only happens after invoke resolves with the tile id.
    const tileOwnBefore = store.currentSession.prompt_tiles.find(t => t.id === 'tile-own')
    expect(tileOwnBefore.responses['shared-model'].content).toBe('')

    resolveInvoke('tile-own')
    // If mark/replay ordering ever regresses (replay before streaming keys are marked,
    // or buffered complete not clearing its key), this await hangs until the test times out.
    await expect(promise).resolves.toBe('tile-own')

    const tileOwn = store.currentSession.prompt_tiles.find(t => t.id === 'tile-own')
    expect(tileOwn.responses['shared-model'].content).toBe('first second')
    expect(tileOwn.responses['shared-model'].status).toBe('completed')

    // Foreign tile untouched — its buffered chunk was dropped, not applied.
    const tileOther = store.currentSession.prompt_tiles.find(t => t.id === 'tile-other')
    expect(tileOther.responses['shared-model'].content).toBe('untouched')
    expect(tileOther.responses['shared-model'].status).toBe('completed')

    // Buffered complete cleared its streaming key — no leak, no timeout wait.
    expect(store.streamingModels.size).toBe(0)
  })

  it('deleteTile removes the full descendant tree from the current session', async () => {
    vi.spyOn(apiClient.canvas, 'deleteTile').mockResolvedValue()

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [
        { id: 'root', parent_tile_id: null, responses: {} },
        { id: 'child', parent_tile_id: 'root', responses: {} },
        { id: 'grandchild', parent_tile_id: 'child', responses: {} },
        { id: 'other', parent_tile_id: null, responses: {} }
      ],
      debates: []
    }

    await store.deleteTile('root')

    expect(store.currentSession.prompt_tiles.map(tile => tile.id)).toEqual(['other'])
  })

  it('deleteTile restores the previous canvas tree if the backend delete fails', async () => {
    vi.spyOn(apiClient.canvas, 'deleteTile').mockRejectedValue(new Error('disk write failed'))

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [
        { id: 'root', parent_tile_id: null, responses: {} },
        { id: 'child', parent_tile_id: 'root', responses: {} },
        { id: 'grandchild', parent_tile_id: 'child', responses: {} },
        { id: 'other', parent_tile_id: null, responses: {} }
      ],
      debates: []
    }

    await expect(store.deleteTile('root')).rejects.toThrow('disk write failed')
    expect(store.currentSession.prompt_tiles.map(tile => tile.id)).toEqual([
      'root',
      'child',
      'grandchild',
      'other'
    ])
  })

  it('deleteTile removes debates that depend on the deleted subtree', async () => {
    vi.spyOn(apiClient.canvas, 'deleteTile').mockResolvedValue()

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [
        { id: 'root', parent_tile_id: null, responses: {} },
        { id: 'child', parent_tile_id: 'root', parent_model_id: 'model-a', responses: {} },
        { id: 'other', parent_tile_id: null, responses: {} }
      ],
      debates: [
        { id: 'debate-child', source_tile_ids: ['child'], participating_models: ['model-a'] },
        { id: 'debate-other', source_tile_ids: ['other'], participating_models: ['model-b'] }
      ]
    }

    await store.deleteTile('root')

    expect(store.currentSession.debates.map(debate => debate.id)).toEqual(['debate-other'])
  })

  it('deleteResponse removes only the deleted model branch and dependent debates', async () => {
    vi.spyOn(apiClient.canvas, 'deleteResponse').mockResolvedValue()

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [
        {
          id: 'root',
          parent_tile_id: null,
          models: ['model-a', 'model-b'],
          responses: {
            'model-a': {
              status: 'completed',
              content: 'A',
              position: { x: 0, y: 0, width: 280, height: 200 }
            },
            'model-b': {
              status: 'completed',
              content: 'B',
              position: { x: 0, y: 220, width: 280, height: 200 }
            }
          }
        },
        {
          id: 'branch-a',
          parent_tile_id: 'root',
          parent_model_id: 'model-a',
          models: ['model-a'],
          responses: {
            'model-a': {
              status: 'completed',
              content: 'branch-a',
              position: { x: 500, y: 0, width: 280, height: 200 }
            }
          }
        },
        {
          id: 'branch-a-child',
          parent_tile_id: 'branch-a',
          parent_model_id: 'model-a',
          models: ['model-a'],
          responses: {
            'model-a': {
              status: 'completed',
              content: 'branch-a-child',
              position: { x: 1000, y: 0, width: 280, height: 200 }
            }
          }
        },
        {
          id: 'branch-b',
          parent_tile_id: 'root',
          parent_model_id: 'model-b',
          models: ['model-b'],
          responses: {
            'model-b': {
              status: 'completed',
              content: 'branch-b',
              position: { x: 500, y: 400, width: 280, height: 200 }
            }
          }
        }
      ],
      debates: [
        { id: 'debate-a', source_tile_ids: ['root'], participating_models: ['model-a'] },
        { id: 'debate-branch-a', source_tile_ids: ['branch-a'], participating_models: ['model-a'] },
        { id: 'debate-b', source_tile_ids: ['root'], participating_models: ['model-b'] }
      ]
    }

    await store.deleteResponse('root', 'model-a')

    expect(apiClient.canvas.deleteResponse).toHaveBeenCalledWith('session-1', 'root', 'model-a')
    expect(store.currentSession.prompt_tiles.map(tile => tile.id)).toEqual(['root', 'branch-b'])
    expect(store.currentSession.prompt_tiles[0].models).toEqual(['model-b'])
    expect(store.currentSession.prompt_tiles[0].responses['model-a']).toBeUndefined()
    expect(store.currentSession.debates.map(debate => debate.id)).toEqual(['debate-b'])
  })

  it('recordPreferenceFeedback stores explicit canvas feedback against the current session', async () => {
    const feedbackSpy = vi.spyOn(apiClient.twin, 'recordCanvasFeedback').mockResolvedValue({
      trace_event_id: 'evt-1',
      created_record_ids: ['rec-1']
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: []
    }

    const result = await store.recordPreferenceFeedback('tile-1', 'model-a', 'accept', 'This answer matches me')

    expect(feedbackSpy).toHaveBeenCalledWith('session-1', {
      feedback_type: 'accept',
      response: {
        tile_id: 'tile-1',
        model_id: 'model-a'
      },
      rationale: 'This answer matches me',
      content: null
    })
    expect(result.created_record_ids).toEqual(['rec-1'])
  })

  it('session_saved reconciles silently mid-stream: no loading flash, no clobbered stream content, no reverted drag', async () => {
    const handlers = []
    listenMock.mockImplementation(async (_eventName, handler) => {
      handlers.push(handler)
      return unlistenMock
    })
    function broadcast(payload) {
      handlers.slice().forEach(handler => handler({ payload }))
    }

    let resolveGet
    vi.spyOn(apiClient.canvas, 'get').mockImplementation(() => new Promise(resolve => { resolveGet = resolve }))
    vi.spyOn(apiClient.canvas, 'updateTilePosition').mockResolvedValue()

    vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      broadcast({
        session_id: 'session-1',
        type: 'tile_created',
        tile: {
          id: 'tile-1',
          prompt: 'Hello',
          position: { x: 0, y: 0, width: 200, height: 120 },
          responses: {
            'openai/gpt-4': { status: 'pending', content: '', position: { x: 300, y: 0, width: 280, height: 200 } }
          }
        }
      })
      return 'tile-1'
    })

    const store = useCanvasStore()
    store.currentSession = { id: 'session-1', prompt_tiles: [], debates: [] }

    const promise = store.sendPrompt({ prompt: 'Hello', models: ['openai/gpt-4'] })
    await flushPromises()

    // Partial content streams in
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-1', model_id: 'openai/gpt-4', chunk: 'Partial answer' })

    // User drags the tile locally, inside the ~150ms position-debounce window
    store.updateTilePosition('tile-1', { x: 999, y: 999 })

    // Backend fires session_saved mid-stream (model is still marked streaming, not complete)
    broadcast({ session_id: 'session-1', type: 'session_saved' })
    await flushPromises()

    // The reconciliation fetch is still in flight (resolveGet not called yet) — loading
    // must never flip true, unlike the old wholesale loadSession() behavior.
    expect(store.loading).toBe(false)

    // Server's disk snapshot predates the chunk/drag above (stale content + stale position)
    resolveGet({
      id: 'session-1',
      prompt_tiles: [
        {
          id: 'tile-1',
          prompt: 'Hello',
          position: { x: 0, y: 0, width: 200, height: 120 },
          responses: {
            'openai/gpt-4': { status: 'pending', content: '', position: { x: 300, y: 0, width: 280, height: 200 } }
          }
        }
      ],
      debates: []
    })
    await flushPromises()

    expect(store.loading).toBe(false)
    expect(store.currentSession.prompt_tiles[0].responses['openai/gpt-4'].content).toBe('Partial answer')
    expect(store.currentSession.prompt_tiles[0].position).toMatchObject({ x: 999, y: 999 })

    // Finish the stream normally
    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'openai/gpt-4' })
    await promise

    expect(store.streamingModels.size).toBe(0)
  })

  it('drops a stale session_saved reconciliation when the user has switched to another session', async () => {
    const handlers = []
    listenMock.mockImplementation(async (_eventName, handler) => {
      handlers.push(handler)
      return unlistenMock
    })
    function broadcast(payload) {
      handlers.slice().forEach(handler => handler({ payload }))
    }

    // The reconciliation fetch returns session A (the session whose stream finished in
    // the background) — it must NOT be applied once the user is viewing session B.
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({
      id: 'session-A',
      prompt_tiles: [
        {
          id: 'tile-A1',
          prompt: 'Background prompt',
          position: { x: 0, y: 0, width: 200, height: 120 },
          responses: {
            'openai/gpt-4': { status: 'completed', content: 'A answer', position: { x: 300, y: 0, width: 280, height: 200 } }
          }
        }
      ],
      debates: []
    })

    vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      broadcast({
        session_id: 'session-A',
        type: 'tile_created',
        tile: {
          id: 'tile-A1',
          prompt: 'Background prompt',
          position: { x: 0, y: 0, width: 200, height: 120 },
          responses: {
            'openai/gpt-4': { status: 'pending', content: '', position: { x: 300, y: 0, width: 280, height: 200 } }
          }
        }
      })
      return 'tile-A1'
    })

    const store = useCanvasStore()
    store.currentSession = { id: 'session-A', prompt_tiles: [], debates: [] }

    const promise = store.sendPrompt({ prompt: 'Background prompt', models: ['openai/gpt-4'] })
    await flushPromises()

    // User switches to session B while A's stream is still in flight
    store.currentSession = {
      id: 'session-B',
      prompt_tiles: [
        {
          id: 'tile-B1',
          prompt: 'B prompt',
          position: { x: 10, y: 10, width: 200, height: 120 },
          responses: {}
        }
      ],
      debates: []
    }

    // A's backend save lands — its session_saved must be dropped, not rendered under B
    broadcast({ session_id: 'session-A', type: 'session_saved' })
    await flushPromises()

    expect(store.currentSession.id).toBe('session-B')
    expect(store.currentSession.prompt_tiles.map(t => t.id)).toEqual(['tile-B1'])

    // Let A's stream finish so the operation resolves cleanly
    broadcast({ session_id: 'session-A', type: 'complete', tile_id: 'tile-A1', model_id: 'openai/gpt-4' })
    await promise
    expect(store.streamingModels.size).toBe(0)
  })

  it('loadSession keeps persisted branch_memories as the source of truth', async () => {
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({
      id: 'session-1',
      prompt_tiles: [
        {
          id: 'tile-1',
          prompt: 'Hello',
          responses: {
            'openai/gpt-4': {
              status: 'completed',
              content: 'Hi',
              position: { x: 0, y: 0, width: 280, height: 200 }
            }
          }
        }
      ],
      debates: [],
      branch_memories: {
        'tile-1::openai/gpt-4': {
          version: 2,
          goal: 'Stay on the parent branch',
          discussed: 'We compared two schools',
          nuances: 'Cost still open',
          updated_at: '2026-09-19T00:00:00Z'
        }
      }
    })

    const store = useCanvasStore()
    await store.loadSession('session-1')

    expect(store.currentSession.branch_memories['tile-1::openai/gpt-4']).toMatchObject({
      version: 2,
      goal: 'Stay on the parent branch',
      discussed: 'We compared two schools'
    })
  })

  it('applyWorkingMemoryUpdate writes only the branch it belongs to', () => {
    const store = useCanvasStore()
    const memoryA = {
      version: 1,
      goal: 'A dream',
      summary: 'A',
      updated_at: '2026-09-19T00:00:00Z'
    }
    const memoryB = {
      version: 1,
      goal: 'B dream',
      summary: 'B',
      updated_at: '2026-09-19T01:00:00Z'
    }

    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: [],
      branch_memories: {
        'tile-1::model-a': memoryA
      }
    }

    store.applyWorkingMemoryUpdate({
      session_id: 'session-1',
      branch_key: 'tile-1::model-b',
      working_memory: memoryB
    })

    expect(store.currentSession.branch_memories['tile-1::model-a']).toMatchObject({ goal: 'A dream' })
    expect(store.currentSession.branch_memories['tile-1::model-b']).toMatchObject({ goal: 'B dream' })

    store.applyWorkingMemoryUpdate({
      session_id: 'session-1',
      branch_key: 'tile-1::model-a',
      working_memory: { ...memoryA, goal: 'A updated', version: 2 }
    })

    expect(store.currentSession.branch_memories['tile-1::model-a'].goal).toBe('A updated')
    expect(store.currentSession.branch_memories['tile-1::model-b'].goal).toBe('B dream')
  })

  it('applyWorkingMemoryUpdate ignores events for a different session and empty branch_key', () => {
    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: [],
      branch_memories: {}
    }

    store.applyWorkingMemoryUpdate({
      session_id: 'session-other',
      branch_key: 'tile-1::model-a',
      working_memory: { goal: 'other' }
    })
    store.applyWorkingMemoryUpdate({
      session_id: 'session-1',
      branch_key: '',
      working_memory: { goal: 'no-key' }
    })

    expect(store.currentSession.branch_memories).toEqual({})
  })

  it('mergeSavedSession drops branch memories the backend no longer has', async () => {
    const handlers = []
    listenMock.mockImplementation(async (_eventName, handler) => {
      handlers.push(handler)
      return unlistenMock
    })
    function broadcast(payload) {
      handlers.slice().forEach(handler => handler({ payload }))
    }

    let resolveGet
    vi.spyOn(apiClient.canvas, 'get').mockImplementation(() => new Promise(resolve => {
      resolveGet = resolve
    }))
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      broadcast({
        session_id: 'session-1',
        type: 'tile_created',
        tile: {
          id: 'tile-1',
          prompt: 'Hello',
          position: { x: 0, y: 0, width: 200, height: 120 },
          responses: {
            'openai/gpt-4': { status: 'pending', content: '', position: { x: 300, y: 0, width: 280, height: 200 } }
          }
        }
      })
      return 'tile-1'
    })

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: [],
      branch_memories: {
        'tile-local::model-a': { goal: 'local only', updated_at: '2026-09-19T00:00:00Z' }
      }
    }

    const promise = store.sendPrompt({ prompt: 'Hello', models: ['openai/gpt-4'] })
    await flushPromises()
    broadcast({ session_id: 'session-1', type: 'session_saved' })
    await flushPromises()

    resolveGet({
      id: 'session-1',
      prompt_tiles: [
        {
          id: 'tile-1',
          prompt: 'Hello',
          position: { x: 0, y: 0, width: 200, height: 120 },
          responses: {
            'openai/gpt-4': { status: 'pending', content: '', position: { x: 300, y: 0, width: 280, height: 200 } }
          }
        }
      ],
      debates: [],
      branch_memories: {
        'tile-fetched::model-b': { goal: 'from disk', updated_at: '2026-09-19T01:00:00Z' }
      }
    })
    await flushPromises()

    expect(store.currentSession.branch_memories).toEqual({
      'tile-fetched::model-b': { goal: 'from disk', updated_at: '2026-09-19T01:00:00Z' }
    })

    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'openai/gpt-4' })
    await promise
  })

  it('resolveToolbarMemory hides empty dreams and prefers the selected branch key', () => {
    const memories = {
      'tile-1::model-a': {
        goal: 'Selected dream',
        updated_at: '2026-09-19T00:00:00Z'
      },
      'tile-1::model-b': {
        goal: 'Newer dream',
        updated_at: '2026-09-19T02:00:00Z'
      },
      'tile-1::model-empty': {
        goal: '',
        summary: '',
        updated_at: '2026-09-19T03:00:00Z'
      }
    }

    expect(resolveToolbarMemory(memories, 'tile-1::model-a').goal).toBe('Selected dream')
    expect(resolveToolbarMemory({
      'tile-1::model-a': memories['tile-1::model-a'],
      'tile-1::model-b': memories['tile-1::model-b']
    }, null).goal).toBe('Newer dream')
    expect(resolveToolbarMemory(memories, 'tile-1::model-empty')).toBeNull()
    expect(resolveToolbarMemory(memories, null)).toBeNull()
    expect(resolveToolbarMemory({}, null)).toBeNull()
  })

  function captureBroadcast() {
    const handlers = []
    listenMock.mockImplementation(async (_eventName, handler) => {
      handlers.push(handler)
      return unlistenMock
    })
    return payload => handlers.slice().forEach(handler => handler({ payload }))
  }

  it('ignores a tile_created that arrives after the user switched sessions', async () => {
    const broadcast = captureBroadcast()
    let resolveInvoke
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(
      () => new Promise(resolve => { resolveInvoke = resolve })
    )

    const store = useCanvasStore()
    store.currentSession = { id: 'session-A', prompt_tiles: [], debates: [] }
    const promise = store.sendPrompt({ prompt: 'A prompt', models: ['openai/gpt-4'] })
    await flushPromises()

    store.currentSession = { id: 'session-B', prompt_tiles: [], debates: [] }
    broadcast({
      session_id: 'session-A',
      type: 'tile_created',
      tile: { id: 'tile-A1', responses: { 'openai/gpt-4': { status: 'pending', content: '' } } }
    })
    expect(store.currentSession.prompt_tiles).toEqual([])

    resolveInvoke('tile-A1')
    await flushPromises()
    broadcast({ session_id: 'session-A', type: 'complete', tile_id: 'tile-A1', model_id: 'openai/gpt-4' })
    await promise
    expect(store.currentSession.id).toBe('session-B')
  })

  it('a debate that ends while its canvas is being opened is not left running', async () => {
    const broadcast = captureBroadcast()
    const saved = status => ({ id: 'session-A', prompt_tiles: [], debates: [{ id: 'debate-1', participating_models: ['m'], status }] })
    vi.spyOn(apiClient.canvas, 'continueDebate').mockResolvedValue(undefined)
    const replies = []
    vi.spyOn(apiClient.canvas, 'get').mockImplementation(() => new Promise(resolve => replies.push(resolve)))

    const store = useCanvasStore()
    store.currentSession = saved('active')
    const promise = store.continueDebate('debate-1', 'Go on')
    await flushPromises()
    store.currentSession = { id: 'session-B', prompt_tiles: [], debates: [] }

    const opening = store.loadSession('session-A')
    broadcast({ session_id: 'session-A', type: 'debate_complete', debate_id: 'debate-1' })
    replies[0](saved('active'))
    await opening
    replies[1]?.(saved('completed'))
    await promise

    expect(store.currentSession.debates[0].status).toBe('completed')
  })

  it('debate_complete does not bring back an abandoned session', async () => {
    const broadcast = captureBroadcast()
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({ id: 'session-A', prompt_tiles: [], debates: [] })
    vi.spyOn(apiClient.canvas, 'continueDebate').mockResolvedValue(undefined)

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-A',
      prompt_tiles: [],
      debates: [{ id: 'debate-1', participating_models: ['m'] }]
    }
    const promise = store.continueDebate('debate-1', 'Go on')
    await flushPromises()

    store.currentSession = { id: 'session-B', prompt_tiles: [], debates: [] }
    broadcast({ session_id: 'session-A', type: 'debate_complete', debate_id: 'debate-1' })
    await promise

    expect(store.currentSession.id).toBe('session-B')
  })

  it('a slow stream still completes after minutes of silence', async () => {
    vi.useFakeTimers()
    try {
      const broadcast = captureBroadcast()
      vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
        broadcast({
          session_id: 'session-1',
          type: 'tile_created',
          tile: { id: 'tile-1', responses: { m: { status: 'pending', content: '' } } }
        })
        return 'tile-1'
      })

      const store = useCanvasStore()
      store.currentSession = { id: 'session-1', prompt_tiles: [], debates: [] }
      let settled = false
      const promise = store.sendPrompt({ prompt: 'Long run', models: ['m'] }).then(() => { settled = true })

      await vi.advanceTimersByTimeAsync(200000)
      expect(settled).toBe(false)
      expect(unlistenMock).not.toHaveBeenCalled()

      broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-1', model_id: 'm', chunk: 'late answer' })
      broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'm' })
      await vi.advanceTimersByTimeAsync(200)
      await promise
      expect(store.currentSession.prompt_tiles[0].responses.m).toMatchObject({ status: 'completed', content: 'late answer' })
      expect(store.streamingModels.size).toBe(0)
      expect(unlistenMock).toHaveBeenCalled()
    } finally {
      vi.useRealTimers()
    }
  })

  it('scopes concurrent debates: no doubled chunks, streaming survives the other debate completing', async () => {
    const broadcast = captureBroadcast()
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({ id: 'session-1', prompt_tiles: [], debates: [] })
    const resolvers = []
    vi.spyOn(apiClient.canvas, 'startDebate').mockImplementation(
      () => new Promise(resolve => { resolvers.push(resolve) })
    )

    const store = useCanvasStore()
    store.currentSession = { id: 'session-1', prompt_tiles: [], debates: [] }
    const first = store.startDebate([], ['m'])
    await flushPromises()
    const second = store.startDebate([], ['m'])
    await flushPromises()
    resolvers[0]('debate-1')
    resolvers[1]('debate-2')
    await flushPromises()

    for (const id of ['debate-1', 'debate-2']) {
      broadcast({ session_id: 'session-1', type: 'debate_created', debate: { id } })
      broadcast({ session_id: 'session-1', type: 'round_start', debate_id: id, round_number: 1 })
    }
    broadcast({ session_id: 'session-1', type: 'debate_chunk', debate_id: 'debate-1', round_number: 1, model_id: 'm', chunk: 'a' })
    broadcast({ session_id: 'session-1', type: 'debate_chunk', debate_id: 'debate-2', round_number: 1, model_id: 'm', chunk: 'b' })

    expect(store.currentSession.debates.map(d => d.id)).toEqual(['debate-1', 'debate-2'])
    expect(store.debateStreamingContent['debate-1'].models.m).toBe('a')
    expect(store.debateStreamingContent['debate-2'].models.m).toBe('b')

    broadcast({ session_id: 'session-1', type: 'model_complete', debate_id: 'debate-1', model_id: 'm' })
    broadcast({ session_id: 'session-1', type: 'debate_complete', debate_id: 'debate-1' })
    await first
    expect(store.streamingModels.has('m')).toBe(true)

    broadcast({ session_id: 'session-1', type: 'model_complete', debate_id: 'debate-2', model_id: 'm' })
    broadcast({ session_id: 'session-1', type: 'debate_complete', debate_id: 'debate-2' })
    await second
    expect(store.streamingModels.size).toBe(0)
  })

  it('shows a new branch memory from the event and keeps it after session_saved', async () => {
    const broadcast = captureBroadcast()
    // The backend saves the branch memory before it emits working_memory_updated.
    const memory = { version: 3, summary: 'Dreamed goal', question: '' }
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({
      id: 'session-1', prompt_tiles: [], debates: [], branch_memories: { 'tile-1::m': memory }
    })
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockResolvedValue('tile-1')

    const store = useCanvasStore()
    store.currentSession = { id: 'session-1', prompt_tiles: [], debates: [] }
    const promise = store.sendPrompt({ prompt: 'Hi', models: ['m'] })
    await flushPromises()

    broadcast({
      session_id: 'session-1',
      type: 'working_memory_updated',
      branch_key: 'tile-1::m',
      working_memory: memory
    })
    expect(store.currentSession.branch_memories['tile-1::m']).toEqual(memory)
    broadcast({ session_id: 'session-1', type: 'session_saved' })
    await flushPromises()

    expect(store.currentSession.branch_memories['tile-1::m']).toEqual(memory)

    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'm' })
    await promise
  })

  it('keeps the partial text of an answer that ends in an error', async () => {
    const broadcast = captureBroadcast()
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockResolvedValue('tile-1')
    vi.spyOn(apiClient.canvas, 'addModelsToTile').mockResolvedValue()

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [{ id: 'tile-1', responses: { sent: { status: 'pending', content: '' }, added: { status: 'pending', content: '' } } }],
      debates: []
    }
    const sending = store.sendPrompt({ prompt: 'Hi', models: ['sent'] })
    await flushPromises()
    const adding = store.addModelToTile('tile-1', ['added'])
    await flushPromises()
    for (const model_id of ['sent', 'added']) {
      broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-1', model_id, chunk: 'Half an ans' })
      broadcast({ session_id: 'session-1', type: 'error', tile_id: 'tile-1', model_id, error: 'connection lost' })
    }
    await Promise.all([sending, adding])

    const { responses } = store.currentSession.prompt_tiles[0]
    const cutOff = { status: 'error', content: 'Half an ans', error: 'connection lost' }
    expect(responses).toMatchObject({ sent: cutOff, added: cutOff })
  })

  it('a finished regenerate drops the memories that summarised the old answer', async () => {
    const broadcast = captureBroadcast()
    vi.spyOn(apiClient.canvas, 'regenerateResponse').mockResolvedValue()

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [
        { id: 'root', responses: { m: { status: 'completed', content: 'old' }, other: { status: 'completed', content: 'x' } } },
        { id: 'child', parent_tile_id: 'root', parent_model_id: 'm', responses: {} }
      ],
      debates: [],
      branch_memories: { 'root::m': { goal: 'a' }, 'child::m': { goal: 'b' }, 'root::other': { goal: 'c' } }
    }
    const promise = store.regenerateResponse('root', 'm')
    await flushPromises()
    // The listener can be gone before session_saved arrives, so none is sent here.
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'root', model_id: 'm', chunk: 'new' })
    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'root', model_id: 'm' })
    await promise

    expect(Object.keys(store.currentSession.branch_memories)).toEqual(['root::other'])
  })

  it('debate_complete removes a debate that the saved session no longer has', async () => {
    const broadcast = captureBroadcast()
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({
      id: 'session-1', prompt_tiles: [], debates: [{ id: 'kept', status: 'completed' }]
    })
    vi.spyOn(apiClient.canvas, 'continueDebate').mockResolvedValue()

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [],
      debates: [
        { id: 'deleted', status: 'active', participating_models: ['m'] },
        { id: 'kept', status: 'completed', participating_models: ['m'] },
        { id: 'just-created', status: 'active', participating_models: ['m'] }
      ]
    }
    const promise = store.continueDebate('deleted', 'Go on')
    await flushPromises()
    broadcast({ session_id: 'session-1', type: 'debate_complete', debate_id: 'deleted' })
    await promise

    expect(store.currentSession.debates.map(debate => debate.id)).toEqual(['kept', 'just-created'])
  })

  it('deletes two tiles in a row after the session was merged from a save', async () => {
    const tiles = ['a', 'b', 'c'].map(id => ({ id, parent_tile_id: null, models: ['m'], responses: { m: { status: 'completed', content: id } } }))
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({ id: 'session-1', prompt_tiles: tiles, debates: [] })
    vi.spyOn(apiClient.canvas, 'deleteTile').mockResolvedValue()
    vi.spyOn(apiClient.canvas, 'deleteResponse').mockResolvedValue()

    const store = useCanvasStore()
    await store.loadSession('session-1')
    await store.deleteTile('a')
    await store.deleteTile('b')
    await store.deleteResponse('c', 'm')

    expect(store.currentSession.prompt_tiles.map(tile => tile.id)).toEqual(['c'])
    expect(store.currentSession.prompt_tiles[0].responses).toEqual({})
  })

  it('a delete that finishes after a session switch leaves the new session alone', async () => {
    let resolveDelete
    vi.spyOn(apiClient.canvas, 'deleteTile').mockImplementation(() => new Promise(resolve => { resolveDelete = resolve }))

    const store = useCanvasStore()
    store.currentSession = { id: 'session-A', prompt_tiles: [{ id: 'a', responses: {} }], debates: [] }
    const deletion = store.deleteTile('a')
    store.currentSession = { id: 'session-B', prompt_tiles: [{ id: 'a', responses: {} }], debates: [] }
    resolveDelete()
    await deletion

    expect(store.currentSession.prompt_tiles).toHaveLength(1)
  })

  it('loadSession keeps the last requested session when responses arrive out of order', async () => {
    const resolvers = {}
    vi.spyOn(apiClient.canvas, 'get').mockImplementation(id => new Promise(resolve => {
      resolvers[id] = () => resolve({ id, prompt_tiles: [], debates: [] })
    }))

    const store = useCanvasStore()
    const slow = store.loadSession('A')
    const fast = store.loadSession('B')
    resolvers.B()
    await fast
    resolvers.A()
    await slow
    expect(store.currentSession.id).toBe('B')

    const superseded = store.loadSession('A')
    const latest = store.loadSession('B')
    resolvers.A()
    await superseded
    expect(store.loading).toBe(true)
    resolvers.B()
    await latest
    expect(store.loading).toBe(false)
  })

  it('a failed loadSession clears the previous session', async () => {
    const getSpy = vi.spyOn(apiClient.canvas, 'get').mockRejectedValue('Session not found: A')
    const store = useCanvasStore()
    store.currentSession = { id: 'B', prompt_tiles: [], debates: [] }

    await store.loadSession('A')
    expect(store.currentSession).toBeNull()
    expect(store.sessionLoadFailed).toBe(true)

    getSpy.mockResolvedValue({ id: 'B', prompt_tiles: [], debates: [] })
    await store.loadSession('B')
    expect(store.sessionLoadFailed).toBe(false)

    getSpy.mockRejectedValue('disk busy')
    await store.loadSession('B')
    expect(store.currentSession.id).toBe('B')
  })

  it('debate_complete reconciles silently and keeps a dragged tile where it is', async () => {
    const broadcast = captureBroadcast()
    let resolveGet
    vi.spyOn(apiClient.canvas, 'get').mockImplementation(() => new Promise(resolve => { resolveGet = resolve }))
    vi.spyOn(apiClient.canvas, 'continueDebate').mockResolvedValue(undefined)

    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [{ id: 'tile-1', position: { x: 500, y: 0 }, responses: {} }],
      debates: [{ id: 'debate-1', status: 'active', participating_models: ['m'] }]
    }
    const promise = store.continueDebate('debate-1', 'Go on')
    await flushPromises()
    broadcast({ session_id: 'session-1', type: 'debate_complete', debate_id: 'debate-1' })
    await flushPromises()
    expect(store.loading).toBe(false)

    resolveGet({
      id: 'session-1',
      prompt_tiles: [{ id: 'tile-1', position: { x: 0, y: 0 }, responses: {} }],
      debates: [{ id: 'debate-1', status: 'completed', participating_models: ['m'] }]
    })
    await promise
    expect(store.currentSession.debates[0].status).toBe('completed')
    expect(store.currentSession.prompt_tiles[0].position.x).toBe(500)
  })

  it('updateViewport saves each session its own viewport', async () => {
    vi.useFakeTimers()
    try {
      const viewportSpy = vi.spyOn(apiClient.canvas, 'updateViewport').mockResolvedValue()
      const store = useCanvasStore()
      const own = { x: 0, y: 0, zoom: 1 }
      store.currentSession = { id: 'N', prompt_tiles: [], debates: [], viewport: own }

      store.updateViewport('A', { x: 9, y: 9, zoom: 2 })
      expect(store.currentSession.viewport).toEqual(own)
      store.updateViewport('N', { x: 3, y: 3, zoom: 1 })
      expect(store.currentSession.viewport.x).toBe(3)
      await vi.advanceTimersByTimeAsync(200)

      expect(viewportSpy.mock.calls).toEqual([
        ['A', { x: 9, y: 9, zoom: 2 }],
        ['N', { x: 3, y: 3, zoom: 1 }]
      ])
    } finally {
      vi.useRealTimers()
    }
  })

  it('a save from another operation does not blank a finished answer that is not on disk yet', async () => {
    const broadcast = captureBroadcast()
    const pending = { status: 'pending', content: '' }
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({
      id: 'session-1',
      prompt_tiles: [{ id: 'tile-1', responses: { fast: pending, broken: pending, slow: pending } }],
      debates: []
    })
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockImplementation(async () => {
      broadcast({
        session_id: 'session-1',
        type: 'tile_created',
        tile: { id: 'tile-1', responses: { fast: { ...pending }, broken: { ...pending }, slow: { ...pending } } }
      })
      return 'tile-1'
    })

    const store = useCanvasStore()
    store.currentSession = { id: 'session-1', prompt_tiles: [], debates: [] }
    const promise = store.sendPrompt({ prompt: 'Hi', models: ['fast', 'broken', 'slow'] })
    await flushPromises()
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-1', model_id: 'fast', chunk: 'FAST ANSWER' })
    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'fast' })
    broadcast({ session_id: 'session-1', type: 'error', tile_id: 'tile-1', model_id: 'broken', error: 'rate limited' })
    broadcast({ session_id: 'session-1', type: 'session_saved' })
    await flushPromises()

    const { fast, broken } = store.currentSession.prompt_tiles[0].responses
    expect([fast.status, fast.content]).toEqual(['completed', 'FAST ANSWER'])
    expect([broken.status, broken.error]).toEqual(['error', 'rate limited'])

    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'slow' })
    await promise
  })

  it('deleting a tile or a response removes its branch memory from the toolbar', async () => {
    vi.spyOn(apiClient.canvas, 'deleteTile').mockResolvedValue()
    vi.spyOn(apiClient.canvas, 'deleteResponse').mockResolvedValue()
    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [
        { id: 'root', models: ['m', 'n'], responses: { m: {}, n: {} } },
        { id: 'child', parent_tile_id: 'root', parent_model_id: 'm', models: ['m'], responses: { m: {} } },
        { id: 'other', models: ['m'], responses: { m: {} } }
      ],
      debates: [],
      branch_memories: { 'root::m': { goal: '1' }, 'root::n': { goal: '2' }, 'child::m': { goal: '3' }, 'other::m': { goal: '4' } }
    }

    await store.deleteResponse('root', 'm')
    expect(Object.keys(store.currentSession.branch_memories)).toEqual(['root::n', 'other::m'])
    await store.deleteTile('root')
    expect(Object.keys(store.currentSession.branch_memories)).toEqual(['other::m'])
  })

  function sentPositions() {
    const spy = vi.spyOn(apiClient.canvas, 'sendPrompt').mockRejectedValue(new Error('stop here'))
    return () => spy.mock.calls.map(call => call[1].position)
  }

  function placedSession() {
    const response = (x, y) => ({ status: 'completed', content: 'Answer', position: { x, y, width: 280, height: 200 } })
    return {
      id: 'session-1',
      prompt_tiles: [{
        id: 'root',
        position: { x: 0, y: 0, width: 400, height: 300 },
        responses: { 'model-a': response(480, 0), 'model-b': response(480, 300) }
      }],
      debates: [{ id: 'debate-1', position: { x: 860, y: 100, width: 400, height: 900 } }]
    }
  }

  it('sendPrompt places a prompt without a parent below everything on the canvas', async () => {
    const positions = sentPositions()
    const store = useCanvasStore()
    store.currentSession = placedSession()

    await store.sendPrompt({ prompt: 'New topic', models: ['model-a'] }).catch(() => {})

    expect(positions()[0].y).toBeGreaterThan(1000)
  })

  it('sendPrompt gives each branch of one answer its own free space', async () => {
    const positions = sentPositions()
    const store = useCanvasStore()
    store.currentSession = { ...placedSession(), debates: [] }

    await store.sendPrompt({
      prompt: 'First', models: ['model-a', 'model-b'], parentTileId: 'root', parentModelId: 'model-a'
    }).catch(() => {})
    const [first] = positions()
    // model-b's answer sits right under model-a's.
    expect(first).toMatchObject({ x: 480, width: 400, height: 300 })
    expect(first.y).toBeGreaterThanOrEqual(500)

    store.currentSession.prompt_tiles.push({
      id: 'child',
      position: first,
      responses: {
        'model-a': { position: { x: 960, y: first.y, width: 280, height: 200 } },
        'model-b': { position: { x: 960, y: first.y + 300, width: 280, height: 200 } }
      }
    })
    await store.sendPrompt({
      prompt: 'Second', models: ['model-a'], parentTileId: 'root', parentModelId: 'model-a'
    }).catch(() => {})
    expect(positions()[1].x).toBe(480)
    expect(positions()[1].y).toBeGreaterThanOrEqual(first.y + 500)
  })

  it('keeps the tile count of the session list up to date', async () => {
    const broadcast = captureBroadcast()
    const saved = {
      id: 'session-1',
      updated_at: '2026-01-02T00:00:00Z',
      prompt_tiles: [{ id: 'tile-1', responses: { m: { status: 'completed', content: 'Hi' } } }],
      debates: []
    }
    vi.spyOn(apiClient.canvas, 'create').mockResolvedValue({
      id: 'session-1', updated_at: '2026-01-01T00:00:00Z', prompt_tiles: [], debates: []
    })
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue(saved)
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockResolvedValue('tile-1')
    vi.spyOn(apiClient.canvas, 'deleteTile').mockResolvedValue()
    const store = useCanvasStore()

    await store.createSession({ title: 'New' })
    expect(store.sessions[0].tile_count).toBe(0)

    const promise = store.sendPrompt({ prompt: 'Hi', models: ['m'] })
    await flushPromises()
    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'm' })
    broadcast({ session_id: 'session-1', type: 'session_saved' })
    await flushPromises()
    await promise
    expect(store.sessions[0]).toMatchObject({ tile_count: 1, updated_at: '2026-01-02T00:00:00Z' })

    await store.deleteTile('tile-1')
    expect(store.sessions[0].tile_count).toBe(0)
  })

  it('shows the model that really answered when a regenerate changed it', async () => {
    const broadcast = captureBroadcast()
    const tile = model_name => ({ id: 'tile-1', responses: { 'openai/gpt-4o': { status: 'completed', content: 'Hi', model_name } } })
    vi.spyOn(apiClient.canvas, 'regenerateResponse').mockResolvedValue()
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue({ id: 'session-1', prompt_tiles: [tile('llama3.1:8b')], debates: [] })
    const store = useCanvasStore()
    store.currentSession = { id: 'session-1', prompt_tiles: [tile('gpt-4o')], debates: [] }

    const promise = store.regenerateResponse('tile-1', 'openai/gpt-4o')
    await flushPromises()
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-1', model_id: 'openai/gpt-4o', chunk: 'New' })
    broadcast({ session_id: 'session-1', type: 'session_saved' })
    await flushPromises()

    expect(store.currentSession.prompt_tiles[0].responses['openai/gpt-4o']).toMatchObject({ content: 'New', model_name: 'llama3.1:8b' })
    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'openai/gpt-4o' })
    await promise
  })

  it('counts a new prompt in the session list as soon as its tile appears', async () => {
    const broadcast = captureBroadcast()
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockResolvedValue('tile-1')
    const store = useCanvasStore()
    store.currentSession = { id: 'session-1', prompt_tiles: [], debates: [] }
    store.sessions = [{ id: 'session-1', tile_count: 0 }]

    const promise = store.sendPrompt({ prompt: 'Hi', models: ['m'] })
    await flushPromises()
    broadcast({ session_id: 'session-1', type: 'tile_created', tile: { id: 'tile-1', responses: { m: { status: 'pending', content: '' } } } })
    expect(store.sessions[0].tile_count).toBe(1)

    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'm' })
    await promise
  })

  function answeredTile(answers) {
    return {
      id: 'tile-1',
      responses: Object.fromEntries(Object.entries(answers).map(([modelId, content]) => [modelId, { status: 'completed', content }]))
    }
  }

  function savedSession(tile) {
    return { id: 'session-1', prompt_tiles: [tile], debates: [] }
  }

  it('a save announced before the last event leaves open answers open', async () => {
    const broadcast = captureBroadcast()
    vi.spyOn(apiClient.canvas, 'sendPrompt').mockResolvedValue('tile-1')
    vi.spyOn(apiClient.canvas, 'get').mockImplementation(async () => {
      const tile = answeredTile({ fast: 'FAST', slow: '' })
      tile.responses.slow.status = 'pending'
      return savedSession(tile)
    })
    const store = useCanvasStore()
    store.currentSession = savedSession({
      id: 'tile-1',
      responses: { fast: { status: 'pending', content: '' }, slow: { status: 'pending', content: '' } }
    })
    const statuses = () => Object.values(store.currentSession.prompt_tiles[0].responses).map(r => [r.status, r.content])

    const promise = store.sendPrompt({ prompt: 'Hi', models: ['fast', 'slow'] })
    await flushPromises()
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-1', model_id: 'fast', chunk: 'FAST' })
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-1', model_id: 'slow', chunk: 'SL' })
    broadcast({ session_id: 'session-1', type: 'session_saved' })
    await flushPromises()
    expect(statuses()).toEqual([['streaming', 'FAST'], ['streaming', 'SL']])

    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'fast' })
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-1', model_id: 'slow', chunk: 'OW' })
    broadcast({ session_id: 'session-1', type: 'error', tile_id: 'tile-1', model_id: 'slow', error: 'Failed to save response: disk full' })
    await promise
    expect(statuses()).toEqual([['completed', 'FAST'], ['error', 'SLOW']])
  })

  it('a slow reload of an older save does not bring back an old answer', async () => {
    const broadcast = captureBroadcast()
    vi.spyOn(apiClient.canvas, 'regenerateResponse').mockResolvedValue()
    let saved = answeredTile({ a: 'old a', b: 'old b' })
    const loads = []
    vi.spyOn(apiClient.canvas, 'get').mockImplementation(() => {
      const copy = savedSession(structuredClone(saved))
      return new Promise(resolve => loads.push(() => resolve(copy)))
    })
    const store = useCanvasStore()
    store.currentSession = savedSession(answeredTile({ a: 'old a', b: 'old b' }))
    const regenerates = []
    for (const modelId of ['a', 'b']) {
      regenerates.push(store.regenerateResponse('tile-1', modelId))
      await flushPromises()
    }

    for (const [modelId, answers] of [['a', { a: 'new a', b: 'old b' }], ['b', { a: 'new a', b: 'new b' }]]) {
      saved = answeredTile(answers)
      broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-1', model_id: modelId, chunk: `new ${modelId}` })
      broadcast({ session_id: 'session-1', type: 'session_saved' })
      broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: modelId })
    }
    await Promise.all(regenerates)
    for (const finishLoad of loads.reverse()) {
      finishLoad()
      await flushPromises()
    }

    const { a, b } = store.currentSession.prompt_tiles[0].responses
    expect([a.content, b.content]).toEqual(['new a', 'new b'])
  })

  it('keeps an added model that the saved copy does not have yet', async () => {
    const broadcast = captureBroadcast()
    vi.spyOn(apiClient.canvas, 'addModelsToTile').mockResolvedValue()
    vi.spyOn(apiClient.canvas, 'get').mockResolvedValue(savedSession(answeredTile({ a: 'A' })))
    const store = useCanvasStore()
    store.currentSession = savedSession(answeredTile({ a: 'A' }))

    const promise = store.addModelToTile('tile-1', ['b'])
    await flushPromises()
    broadcast({ session_id: 'session-1', type: 'session_saved' })
    broadcast({ session_id: 'session-1', type: 'models_added', tile_id: 'tile-1', responses: { b: { status: 'pending', content: '' } } })
    await flushPromises()
    broadcast({ session_id: 'session-1', type: 'chunk', tile_id: 'tile-1', model_id: 'b', chunk: 'B' })
    expect(store.currentSession.prompt_tiles[0].responses.b?.content).toBe('B')

    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'b' })
    await promise
  })

  it.each([
    ['regenerateResponse', 'regenerateResponse', 'a'],
    ['addModelToTile', 'addModelsToTile', ['a']]
  ])('%s shows the notes its new answer was given', async (action, command, model) => {
    const broadcast = captureBroadcast()
    vi.spyOn(apiClient.canvas, command).mockResolvedValue()
    const store = useCanvasStore()
    store.currentSession = {
      id: 'session-1',
      prompt_tiles: [{ ...answeredTile({ a: 'A' }), context_notes: [{ id: 'old' }] }, { id: 'other', responses: {}, context_notes: [] }],
      debates: []
    }

    const promise = store[action]('tile-1', model)
    await flushPromises()
    broadcast({ session_id: 'session-1', type: 'context_notes', tile_id: 'tile-1', notes: [{ id: 'pinned' }] })
    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'a' })
    await promise

    expect(store.currentSession.prompt_tiles.map(tile => tile.context_notes)).toEqual([[{ id: 'pinned' }], []])
  })

  it('tells the caller once the backend has accepted a prompt', async () => {
    const broadcast = captureBroadcast()
    const sendPromptSpy = vi.spyOn(apiClient.canvas, 'sendPrompt').mockRejectedValueOnce(new Error('disk full')).mockResolvedValue('tile-1')
    const onAccepted = vi.fn()
    const store = useCanvasStore()
    store.currentSession = { id: 'session-1', prompt_tiles: [], debates: [] }

    await expect(store.sendPrompt({ prompt: 'Hi', models: ['m'], onAccepted })).rejects.toThrow('disk full')
    expect(onAccepted).not.toHaveBeenCalled()

    const promise = store.sendPrompt({ prompt: 'Hi', models: ['m'], onAccepted })
    await flushPromises()
    expect(sendPromptSpy).toHaveBeenCalledTimes(2)
    expect(onAccepted).toHaveBeenCalledTimes(1)
    broadcast({ session_id: 'session-1', type: 'complete', tile_id: 'tile-1', model_id: 'm' })
    await promise
  })

  it('updatePinnedNotes changes the session only after the save worked', async () => {
    const store = useCanvasStore()
    store.currentSession = { id: 'session-1', prompt_tiles: [], debates: [], pinned_note_ids: ['note-1'] }
    const update = vi.spyOn(apiClient.canvas, 'update').mockRejectedValueOnce('disk full')

    await expect(store.updatePinnedNotes(['note-1', 'note-2'])).rejects.toBe('disk full')
    expect(store.currentSession.pinned_note_ids).toEqual(['note-1'])

    update.mockResolvedValueOnce()
    await store.updatePinnedNotes(['note-1', 'note-2'])
    expect(store.currentSession.pinned_note_ids).toEqual(['note-1', 'note-2'])
  })

  it('exportTwinData proxies export requests to the twin API', async () => {
    const exportSpy = vi.spyOn(apiClient.twin, 'exportData').mockResolvedValue({
      train: { count: 3 },
      eval: { count: 1 },
      holdout: { count: 1 }
    })

    const store = useCanvasStore()
    const result = await store.exportTwinData({ eval_percentage: 20 })

    expect(exportSpy).toHaveBeenCalledWith({ eval_percentage: 20 })
    expect(result.eval.count).toBe(1)
  })
})
