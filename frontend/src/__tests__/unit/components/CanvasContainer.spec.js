import { describe, expect, it, beforeEach, vi } from 'vitest'
import { mount, flushPromises, RouterLinkStub } from '@vue/test-utils'
import { reactive } from 'vue'
import CanvasContainer from '@/components/canvas/CanvasContainer.vue'
import PromptNode from '@/components/canvas/PromptNode.vue'
import LLMNode from '@/components/canvas/LLMNode.vue'
import DebateNode from '@/components/canvas/DebateNode.vue'
import ConfirmDialog from '@/components/ConfirmDialog.vue'

const { store, getOpenRouterStatus, getStatus, getSettings, updateSettings, listOllamaModels, getConstitutionSetup, saveConstitutionSetup, toastSuccess, toastError } = vi.hoisted(() => ({
  store: {
    currentSession: {
      id: 'session-1',
      title: 'Canvas',
      prompt_tiles: [],
      debates: [],
      viewport: { x: 0, y: 0, zoom: 1 }
    },
    promptTiles: [],
    debates: [],
    availableModels: [{ id: 'openai/gpt-4o', name: 'GPT-4o', context_length: 128000 }],
    loading: false,
    streamingModels: new Set(),
    debateStreamingContent: {},
    loadSession: vi.fn().mockResolvedValue(),
    loadModels: vi.fn().mockResolvedValue(),
    sendPrompt: vi.fn(async ({ onAccepted }) => onAccepted?.()),
    updateTilePosition: vi.fn(),
    updateLLMNodePosition: vi.fn(),
    autoArrange: vi.fn(),
    deleteTile: vi.fn(),
    deleteResponse: vi.fn(),
    updateViewport: vi.fn(),
    startDebate: vi.fn().mockResolvedValue(),
    continueDebate: vi.fn().mockResolvedValue(),
    saveAsNote: vi.fn().mockResolvedValue(),
    thinkHarderFromResponse: vi.fn().mockResolvedValue(),
    addModelToTile: vi.fn().mockResolvedValue(),
    regenerateResponse: vi.fn().mockResolvedValue(),
    updatePinnedNotes: vi.fn().mockResolvedValue(),
    recordPreferenceFeedback: vi.fn().mockResolvedValue(),
    recordCorrectionFeedback: vi.fn().mockResolvedValue(),
    recordSelectionRanking: vi.fn().mockResolvedValue(),
    captureInsight: vi.fn().mockResolvedValue(),
    exportTwinData: vi.fn().mockResolvedValue({
      approved_user_records: { count: 1 },
      candidate_user_records: { count: 0 },
      rejected_user_records: { count: 0 },
      learned_cases: { count: 0 }
    })
  },
  getOpenRouterStatus: vi.fn(),
  getStatus: vi.fn(),
  getSettings: vi.fn(),
  updateSettings: vi.fn(),
  listOllamaModels: vi.fn(),
  getConstitutionSetup: vi.fn(),
  saveConstitutionSetup: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn()
}))

vi.mock('@/stores/canvas', async () => {
  const actual = await vi.importActual('@/stores/canvas')
  return {
    ...actual,
    useCanvasStore: () => reactive(store)
  }
})

vi.mock('@/api/client', () => ({
  settings: {
    get: getSettings,
    getOpenRouterStatus,
    getStatus,
    update: updateSettings,
    listOllamaModels
  },
  twin: {
    getConstitutionSetup,
    saveConstitutionSetup
  },
  isDesktopApp: () => true
}))

vi.mock('@/composables/useToast', () => ({
  useToast: () => ({
    success: toastSuccess,
    error: toastError,
    warning: vi.fn(),
    info: vi.fn(),
    remove: vi.fn(),
    toasts: []
  })
}))

vi.mock('d3-selection', () => ({
  select: () => ({
    call() { return this },
    transition() { return this },
    duration() { return this }
  })
}))

vi.mock('d3-zoom', () => {
  const zoomFn = () => zoomFn
  zoomFn.scaleExtent = () => zoomFn
  zoomFn.filter = () => zoomFn
  zoomFn.on = () => zoomFn

  const zoomIdentity = {
    translate() { return this },
    scale() { return this }
  }

  return {
    zoom: () => zoomFn,
    zoomIdentity
  }
})

vi.mock('d3-force', () => ({
  forceSimulation: () => ({
    force() { return this },
    stop() { return this },
    tick() { return this }
  }),
  forceLink: () => ({
    id() { return this },
    distance() { return this }
  }),
  forceManyBody: () => ({
    strength() { return this }
  }),
  forceCenter: () => ({}),
  forceCollide: () => ({
    radius() { return this }
  })
}))

vi.mock('d3-transition', () => ({}))

function mountContainer(stubs = {}) {
  return mount(CanvasContainer, {
    props: {
      sessionId: 'session-1'
    },
    global: {
      stubs: {
        RouterLink: RouterLinkStub,
        PromptNode: { template: '<div />' },
        LLMNode: {
          props: ['tileId', 'modelId', 'response', 'webSearch', 'availableModels'],
          template: `
            <button class="llm-node-stub" :data-tile-id="tileId" :data-model-id="modelId" :data-web-search="String(webSearch)" @click="$emit('select', { tileId, modelId })" />
          `
        },
        DebateNode: { template: '<div />' },
        AddModelDialog: { template: '<div />' },
        PinnedNotesPanel: { template: '<div />' },
        PromptDialog: {
          props: ['models', 'presets', 'branchContext', 'smartWebSearch', 'openRouterConfigured', 'twinLlmProvider', 'ollamaModel', 'twinIdentity', 'sending', 'error'],
          template: `
            <div class="prompt-dialog-stub">
              <button class="submit-stub" @click="$emit('submit', {
                prompt: 'hello',
                models: ['openai/gpt-4o'],
                systemPrompt: null,
                temperature: 0.7,
                contextMode: 'knowledge_search',
                webSearch: false
              })" />
              <button class="decision-submit-stub" @click="$emit('submit', {
                prompt: 'Should we build Decision Mirror?',
                promptType: 'decision',
                decisionMetadata: {
                  decision: 'Should we build Decision Mirror?',
                  options: ['Decision Mirror', 'Topology'],
                  stakes: 'Product direction',
                  initial_leaning: 'Decision Mirror',
                  review_date: '2026-05-15'
                },
                models: ['openai/gpt-4o'],
                systemPrompt: null,
                temperature: 0.4,
                contextMode: 'twin',
                twinAnswerMode: 'simulation',
                twinLlmProvider: 'ollama',
                webSearch: false
              })" />
              <button class="identity-submit-stub" @click="$emit('submit', {
                prompt: 'Simulate my likely response',
                promptType: 'standard',
                models: ['llama3.1:8b'],
                systemPrompt: null,
                temperature: 0.4,
                contextMode: 'twin',
                twinAnswerMode: 'simulation',
                twinLlmProvider: 'ollama',
                webSearch: false,
                twinIdentitySetup: {
                  twin_name: 'Alex Chen',
                  twin_role: 'founder deciding from product evidence'
                }
              })" />
            </div>
          `
        },
        ...stubs
      }
    }
  })
}

function mountContainerWithPresetPromptStub() {
  return mount(CanvasContainer, {
    props: {
      sessionId: 'session-1'
    },
    global: {
      stubs: {
        PromptNode: { template: '<div />' },
        LLMNode: { template: '<div />' },
        DebateNode: { template: '<div />' },
        AddModelDialog: { template: '<div />' },
        PinnedNotesPanel: { template: '<div />' },
        PromptDialog: {
          props: ['presets'],
          template: `
            <div class="prompt-dialog-stub">
              <div class="preset-count">{{ presets.length }}</div>
              <button class="create-preset-stub" @click="$emit('create-preset', { name: 'Fast trio', modelIds: ['openai/gpt-4o'] })" />
              <button class="update-preset-stub" @click="$emit('update-preset', { id: 'preset-1', modelIds: ['openai/gpt-4o'] })" />
            </div>
          `
        }
      }
    }
  })
}

function mountContainerWithAddModelPromptStub() {
  return mount(CanvasContainer, {
    props: {
      sessionId: 'session-1'
    },
    global: {
      stubs: {
        PromptNode: {
          template: '<button class="prompt-add-model-stub" @click="$emit(\'show-add-model-dialog\', { tileId: \'tile-1\' })">Add model</button>'
        },
        LLMNode: { template: '<div />' },
        DebateNode: { template: '<div />' },
        AddModelDialog: {
          props: ['models', 'existingModelIds'],
          template: `
            <div class="add-model-dialog-stub">
              <span class="existing-models">{{ existingModelIds.join(',') }}</span>
              <span class="available-models">{{ models.map(model => model.id).join(',') }}</span>
              <button class="add-local-model-submit" @click="$emit('submit', ['qwen3:14b'])" />
            </div>
          `
        },
        PinnedNotesPanel: { template: '<div />' },
        PromptDialog: { template: '<div />' }
      }
    }
  })
}

async function openTwinActions(wrapper) {
  await wrapper.findAll('button').find(button => button.text().includes('Twin')).trigger('click')
  await flushPromises()
}

async function submitTwinForm(wrapper, values = {}) {
  for (const [name, value] of Object.entries(values)) {
    await wrapper.find(`.twin-feedback-form [name="${name}"]`).setValue(value)
  }
  await wrapper.find('.twin-feedback-save').trigger('click')
  await flushPromises()
}

describe('CanvasContainer', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    store.currentSession = {
      id: 'session-1',
      title: 'Canvas',
      prompt_tiles: [],
      debates: [],
      viewport: { x: 0, y: 0, zoom: 1 }
    }
    store.promptTiles = []
    store.debates = []
    store.availableModels = [{ id: 'openai/gpt-4o', name: 'GPT-4o', context_length: 128000 }]
    store.sessionLoadFailed = false
    store.loadModels.mockResolvedValue()
    getSettings.mockResolvedValue({ smart_web_search: true, canvas_model_presets: [] })
    getStatus.mockResolvedValue({ smart_web_search: true })
    updateSettings.mockResolvedValue({})
    listOllamaModels.mockResolvedValue([
      { id: 'llama3.1:8b', name: 'llama3.1:8b', provider: 'Ollama' },
      { id: 'qwen3:14b', name: 'qwen3:14b', provider: 'Ollama' }
    ])
    getConstitutionSetup.mockResolvedValue({
      twin_name: 'Alex Chen',
      twin_role: 'founder deciding from product evidence'
    })
    saveConstitutionSetup.mockResolvedValue({})
    toastSuccess.mockReset()
    toastError.mockReset()
  })

  it('hides the Memory chip when branch_memories has no dream', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.currentSession = {
      ...store.currentSession,
      branch_memories: {}
    }

    const wrapper = mountContainer()
    await flushPromises()

    expect(wrapper.find('.toolbar-stats').text()).not.toContain('Memory')
  })

  it('shows the Memory chip for the most recently updated non-empty branch dream', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.currentSession = {
      ...store.currentSession,
      branch_memories: {
        'tile-1::openai/gpt-4o': {
          version: 3,
          goal: 'Choose a school',
          updated_at: '2026-09-19T12:00:00Z'
        }
      }
    }

    const wrapper = mountContainer()
    await flushPromises()

    expect(wrapper.find('.toolbar-stats').text()).toContain('Memory · v3')
  })

  it('surfaces a toast when loadModels fails on mount, instead of leaving PromptDialog with no models and no explanation', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.loadModels.mockRejectedValueOnce(new Error('OpenRouter unreachable'))

    mountContainer()
    await flushPromises()

    expect(toastError).toHaveBeenCalledTimes(1)
    expect(toastError.mock.calls[0][0]).toBe('Failed to load models: OpenRouter unreachable')
  })

  it('persists the outgoing session viewport before loading a newly-switched-to session', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })

    const wrapper = mountContainer()
    await flushPromises()

    // Initial (immediate: true) mount must not treat "no previous session" as a switch
    expect(store.updateViewport).not.toHaveBeenCalled()

    store.loadSession.mockClear()
    store.updateViewport.mockClear()

    await wrapper.setProps({ sessionId: 'session-2' })
    await flushPromises()

    expect(store.updateViewport).toHaveBeenCalledWith('session-1', { x: 0, y: 0, zoom: 1 })
    expect(store.loadSession).toHaveBeenCalledWith('session-2')
    // Old session's viewport must be persisted BEFORE the new session is loaded, or the
    // switch would already be underway (and currentSession already replaced) by the time
    // it fires.
    expect(store.updateViewport.mock.invocationCallOrder[0])
      .toBeLessThan(store.loadSession.mock.invocationCallOrder[0])
  })

  it('opens the prompt dialog without an API key so users can choose a local twin runtime', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: false, is_configured: false })

    const wrapper = mountContainer()
    await flushPromises()
    await wrapper.find('[data-guide="canvas-prompt-btn"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('.prompt-dialog-stub').exists()).toBe(true)
    expect(wrapper.text()).not.toContain('OpenRouter API Key Required')
  })

  it('saves inline Twin Identity before submitting a simulation prompt', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    getConstitutionSetup.mockResolvedValueOnce({
      values: ['evidence-backed work'],
      tastes: [],
      constraints: [],
      somatic_cues: [],
      action_tendencies: []
    }).mockResolvedValue({
      twin_name: 'Alex Chen',
      twin_role: 'founder deciding from product evidence',
      values: ['evidence-backed work'],
      tastes: [],
      constraints: [],
      somatic_cues: [],
      action_tendencies: []
    })
    const wrapper = mountContainer()
    await flushPromises()

    await wrapper.find('[data-guide="canvas-prompt-btn"]').trigger('click')
    await flushPromises()
    await wrapper.find('.identity-submit-stub').trigger('click')
    await flushPromises()

    expect(saveConstitutionSetup).toHaveBeenCalledWith(expect.objectContaining({
      twin_name: 'Alex Chen',
      twin_role: 'founder deciding from product evidence',
      values: ['evidence-backed work']
    }))
    expect(store.sendPrompt).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: 'Simulate my likely response',
        models: ['llama3.1:8b'],
        temperature: 0.4,
        contextMode: 'twin',
        twinAnswerMode: 'simulation',
        twinLlmProvider: 'ollama'
      })
    )
  })

  it('blocks API submit if OpenRouter becomes unavailable after the dialog opens', async () => {
    getOpenRouterStatus
      .mockResolvedValueOnce({ has_key: true, is_configured: true })
      .mockResolvedValueOnce({ has_key: true, is_configured: true })
      .mockResolvedValueOnce({ has_key: false, is_configured: false })

    const wrapper = mountContainer()
    await flushPromises()

    await wrapper.find('[data-guide="canvas-prompt-btn"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('.prompt-dialog-stub').exists()).toBe(true)

    await wrapper.find('.submit-stub').trigger('click')
    await flushPromises()

    expect(store.sendPrompt).not.toHaveBeenCalled()
    expect(wrapper.text()).toContain('OpenRouter API Key Required')
  })

  it('allows a local twin submit without an OpenRouter key', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: false, is_configured: false })
    getStatus.mockResolvedValue({ smart_web_search: true, twin_llm_provider: 'ollama', ollama_model: 'llama3.1:8b' })

    const wrapper = mountContainer()
    await flushPromises()
    await wrapper.find('[data-guide="canvas-prompt-btn"]').trigger('click')
    await flushPromises()
    await wrapper.find('.decision-submit-stub').trigger('click')
    await flushPromises()

    expect(store.sendPrompt).toHaveBeenCalled()
    expect(wrapper.text()).not.toContain('OpenRouter API Key Required')
  })

  it('passes Decision Mirror metadata through the Canvas submit path', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })

    const wrapper = mountContainer()
    await flushPromises()
    await wrapper.find('[data-guide="canvas-prompt-btn"]').trigger('click')
    await flushPromises()
    await wrapper.find('.decision-submit-stub').trigger('click')
    await flushPromises()

    expect(store.sendPrompt).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: 'Should we build Decision Mirror?',
        models: ['openai/gpt-4o'],
        temperature: 0.4,
        contextMode: 'twin',
        twinAnswerMode: 'simulation',
        promptType: 'decision',
        decisionMetadata: {
          decision: 'Should we build Decision Mirror?',
          options: ['Decision Mirror', 'Topology'],
          stakes: 'Product direction',
          initial_leaning: 'Decision Mirror',
          review_date: '2026-05-15'
        },
        twinLlmProvider: 'ollama'
      })
    )
  })

  it('opens a new prompt as a root even after a debate reply was opened', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.debates = [{ id: 'debate-1', source_tile_ids: [], position: { x: 0, y: 0 } }]

    const wrapper = mountContainer()
    await flushPromises()
    wrapper.findComponent(DebateNode).vm.$emit('reply', 'debate-1')
    await flushPromises()
    await wrapper.find('[data-guide="canvas-prompt-btn"]').trigger('click')
    await flushPromises()
    await wrapper.find('.submit-stub').trigger('click')
    await flushPromises()

    expect(store.sendPrompt).toHaveBeenCalledTimes(1)
    expect(store.sendPrompt).toHaveBeenCalledWith({
      prompt: 'hello',
      models: ['openai/gpt-4o'],
      systemPrompt: null,
      temperature: 0.7,
      parentTileId: undefined,
      parentModelId: undefined,
      parentDebateId: undefined,
      contextMode: 'knowledge_search',
      twinAnswerMode: 'simulation',
      webSearch: false,
      promptType: 'standard',
      decisionMetadata: null,
      reasoningEffort: 'none',
      twinLlmProvider: null,
      onAccepted: expect.any(Function)
    })
  })

  it('submits an explicit branch with the selected parent response ids', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [promptTile('parent-tile')]

    const wrapper = mountContainer()
    await flushPromises()
    wrapper.findComponent(LLMNode).vm.$emit('branch', 'parent-tile', 'openai/gpt-4o', 'hello', 'knowledge_search', ['openai/gpt-4o'])
    await flushPromises()

    expect(store.sendPrompt).toHaveBeenCalledTimes(1)
    expect(store.sendPrompt).toHaveBeenCalledWith(expect.objectContaining({
      prompt: 'hello',
      models: ['openai/gpt-4o'],
      parentTileId: 'parent-tile',
      parentModelId: 'openai/gpt-4o',
      contextMode: 'knowledge_search'
    }))
  })

  it('passes prompt tile web-search state through to response nodes', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [
      {
        id: 'tile-web',
        prompt: 'Search the web',
        web_search: true,
        responses: {
          'openai/gpt-4o': {
            status: 'completed',
            content: 'Web answer',
            model_name: 'GPT-4o',
            position: { x: 320, y: 40, width: 280, height: 200 }
          }
        },
        position: { x: 40, y: 40, width: 200, height: 120 }
      },
      {
        id: 'tile-notes',
        prompt: 'Search my notes',
        web_search: false,
        responses: {
          'anthropic/claude-3.5-sonnet': {
            status: 'completed',
            content: 'Note answer',
            model_name: 'Claude',
            position: { x: 320, y: 260, width: 280, height: 200 }
          }
        },
        position: { x: 40, y: 260, width: 200, height: 120 }
      }
    ]

    const wrapper = mountContainer()
    await flushPromises()

    const llmNodes = wrapper.findAll('.llm-node-stub')
    expect(llmNodes).toHaveLength(2)
    expect(llmNodes[0].attributes('data-web-search')).toBe('true')
    expect(llmNodes[1].attributes('data-web-search')).toBe('false')
  })

  it('opens the add-model dialog from a prompt tile and passes existing model ids', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [
      {
        id: 'tile-1',
        prompt: 'Prompt',
        web_search: false,
        responses: {
          'openai/gpt-4o': {
            status: 'completed',
            content: 'Answer',
            model_name: 'GPT-4o',
            position: { x: 320, y: 40, width: 280, height: 200 }
          },
          'anthropic/claude-3.5-sonnet': {
            status: 'completed',
            content: 'Answer',
            model_name: 'Claude',
            position: { x: 320, y: 260, width: 280, height: 200 }
          }
        },
        position: { x: 40, y: 40, width: 200, height: 120 }
      }
    ]

    const wrapper = mountContainerWithAddModelPromptStub()
    await flushPromises()

    await wrapper.find('.prompt-add-model-stub').trigger('click')
    await flushPromises()

    const dialog = wrapper.find('.add-model-dialog-stub')
    expect(dialog.exists()).toBe(true)
    expect(wrapper.find('.existing-models').text()).toContain('openai/gpt-4o')
    expect(wrapper.find('.existing-models').text()).toContain('anthropic/claude-3.5-sonnet')
    expect(wrapper.find('.available-models').text()).toContain('openai/gpt-4o')
  })

  it('uses installed Ollama models when adding a model to a local twin tile', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: false, is_configured: false })
    store.promptTiles = [
      {
        id: 'tile-1',
        prompt: 'Use my twin records',
        prompt_type: 'decision',
        context_mode: 'twin',
        twin_llm_provider: 'ollama',
        web_search: false,
        responses: {
          'llama3.1:8b': {
            status: 'completed',
            content: 'Answer',
            model_name: 'llama3.1:8b',
            position: { x: 320, y: 40, width: 280, height: 200 }
          }
        },
        position: { x: 40, y: 40, width: 200, height: 120 }
      }
    ]

    const wrapper = mountContainerWithAddModelPromptStub()
    await flushPromises()
    await wrapper.find('.prompt-add-model-stub').trigger('click')
    await flushPromises()

    expect(listOllamaModels).toHaveBeenCalled()
    expect(wrapper.find('.existing-models').text()).toContain('llama3.1:8b')
    expect(wrapper.find('.available-models').text()).toContain('qwen3:14b')
    expect(wrapper.find('.available-models').text()).not.toContain('openai/gpt-4o')

    await wrapper.find('.add-local-model-submit').trigger('click')
    await flushPromises()

    expect(store.addModelToTile).toHaveBeenCalledWith('tile-1', ['qwen3:14b'])
  })

  it.each([
    ['full_history tile answered by OpenRouter', { context_mode: 'full_history', twin_llm_provider: 'openrouter' }, 'openrouter', false],
    ['old twin tile while the setting is OpenRouter', { context_mode: 'twin', twin_llm_provider: null }, 'openrouter', false],
    ['old twin tile while the setting is Ollama', { context_mode: 'twin', twin_llm_provider: null }, 'ollama', true],
    ['plain tile while the setting is Ollama', { context_mode: 'none', twin_llm_provider: null }, 'ollama', false]
  ])('add model offers the models that can answer: %s', async (_case, tile, setting, isLocal) => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    getStatus.mockResolvedValue({ twin_llm_provider: setting })
    getSettings.mockResolvedValue({ twin_llm_provider: setting })
    store.promptTiles = [{ ...promptTile('tile-1'), prompt_type: 'standard', ...tile }]
    const wrapper = mountContainerWithAddModelPromptStub()
    await flushPromises()
    await wrapper.find('.prompt-add-model-stub').trigger('click')
    await flushPromises()

    expect(wrapper.find('.available-models').text()).toBe(isLocal ? 'llama3.1:8b,qwen3:14b' : 'openai/gpt-4o')
    expect(listOllamaModels.mock.calls.length > 0).toBe(isLocal)
  })

  it('submits a Private Local prompt in any context mode without an OpenRouter key', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: false, is_configured: false })
    const wrapper = mountContainer()
    await flushPromises()
    await wrapper.findAll('button').find(button => button.text().includes('New Prompt')).trigger('click')
    await flushPromises()
    wrapper.findComponent('.prompt-dialog-stub').vm.$emit('submit', {
      prompt: 'hello',
      models: ['llama3.1:8b'],
      contextMode: 'knowledge_search',
      twinLlmProvider: 'ollama'
    })
    await flushPromises()

    expect(store.sendPrompt).toHaveBeenCalledTimes(1)
    expect(wrapper.text()).not.toContain('API Key Required')
  })

  it('keeps follow-ups and branches of a Private Local answer local', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: false, is_configured: false })
    store.promptTiles = [
      { ...promptTile('local'), context_mode: 'twin', twin_answer_mode: 'advisor', twin_llm_provider: 'ollama' }
    ]
    store.currentSession.prompt_tiles = store.promptTiles
    const wrapper = mountContainer()
    await flushPromises()
    const node = wrapper.findComponent(LLMNode)
    expect(node.props('availableModels').map(model => model.id)).toEqual(['llama3.1:8b', 'qwen3:14b'])

    node.vm.$emit('follow-up', { tileId: 'local', modelId: 'llama3.1:8b', prompt: 'More' })
    await flushPromises()

    expect(store.sendPrompt).toHaveBeenCalledWith(expect.objectContaining({
      parentTileId: 'local', twinAnswerMode: 'advisor', twinLlmProvider: 'ollama'
    }))
  })

  it('keeps a reply local when any answer above it is local', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.debates = [{ id: 'debate-1', source_tile_ids: ['local'], position: { x: 0, y: 0 } }]
    store.promptTiles = [
      { ...promptTile('local'), context_mode: 'twin', twin_llm_provider: 'ollama' },
      { ...promptTile('cloud'), parent_debate_id: 'debate-1', twin_llm_provider: 'openrouter' },
      { ...promptTile('below'), parent_tile_id: 'cloud', twin_llm_provider: 'openrouter' },
      // A damaged file can hold a circle; it must not hang the canvas.
      { ...promptTile('circle'), parent_tile_id: 'circle', twin_llm_provider: 'openrouter' }
    ]
    store.currentSession.prompt_tiles = store.promptTiles
    const wrapper = mountContainer()
    await flushPromises()
    const node = wrapper.findAllComponents(LLMNode).at(2)
    expect(node.props('availableModels').map(model => model.id)).toEqual(['llama3.1:8b', 'qwen3:14b'])

    node.vm.$emit('follow-up', { tileId: 'below', modelId: 'openai/gpt-4o', prompt: 'More' })
    await flushPromises()

    expect(store.sendPrompt).toHaveBeenCalledWith(expect.objectContaining({ parentTileId: 'below', twinLlmProvider: 'ollama' }))
  })

  it('opens a reply to a debate over a cloud answer below a local one as local', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [
      { ...promptTile('local'), context_mode: 'twin', twin_llm_provider: 'ollama' },
      { ...promptTile('cloud'), parent_tile_id: 'local', twin_llm_provider: 'openrouter' }
    ]
    store.debates = [{ id: 'debate-1', source_tile_ids: ['cloud'], position: { x: 0, y: 0 } }]
    const wrapper = mountContainer()
    await flushPromises()

    wrapper.findComponent(DebateNode).vm.$emit('reply', 'debate-1')
    await flushPromises()

    expect(wrapper.findComponent('.prompt-dialog-stub').props('branchContext')).toEqual({ parentDebateId: 'debate-1', isLocal: true })
  })

  it('leaves the provider of a cloud follow-up to the backend', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [
      { ...promptTile('cloud'), context_mode: 'full_history', twin_answer_mode: 'advisor', twin_llm_provider: 'openrouter' }
    ]
    store.currentSession.prompt_tiles = store.promptTiles
    const wrapper = mountContainer()
    await flushPromises()
    const node = wrapper.findComponent(LLMNode)
    expect(node.props('availableModels').map(model => model.id)).toEqual(['openai/gpt-4o'])

    node.vm.$emit('branch', 'cloud', 'openai/gpt-4o', 'More', 'twin', ['openai/gpt-4o'])
    await flushPromises()

    expect(store.sendPrompt).toHaveBeenCalledWith(expect.objectContaining({
      parentTileId: 'cloud', twinAnswerMode: 'simulation', twinLlmProvider: null
    }))
  })

  it.each([['ollama', true], ['openrouter', false]])('opens a reply to a debate between %s answers on that runtime', async (provider, isLocal) => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [{ ...promptTile('source'), context_mode: 'twin', twin_llm_provider: provider }]
    store.debates = [{ id: 'debate-1', source_tile_ids: ['source'], recap: 'They agreed.', position: { x: 0, y: 0 } }]
    const wrapper = mountContainer()
    await flushPromises()

    wrapper.findComponent(DebateNode).vm.$emit('reply', 'debate-1')
    await flushPromises()

    const dialog = wrapper.findComponent('.prompt-dialog-stub')
    expect(dialog.props('branchContext')).toEqual({ parentDebateId: 'debate-1', isLocal })
    expect(dialog.props('twinLlmProvider')).toBe(isLocal ? 'ollama' : 'openrouter')
    expect(dialog.props('models').map(model => model.id)).toEqual(isLocal ? ['llama3.1:8b', 'qwen3:14b'] : ['openai/gpt-4o'])
  })

  it('opens a debate reply on the runtime saved in Settings since the canvas was opened', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    getStatus.mockResolvedValue({ twin_llm_provider: 'openrouter' })
    store.debates = [{ id: 'debate-1', source_tile_ids: [], position: { x: 0, y: 0 } }]
    const wrapper = mountContainer()
    await flushPromises()

    getStatus.mockResolvedValue({ twin_llm_provider: 'ollama' })
    wrapper.findComponent(DebateNode).vm.$emit('reply', 'debate-1')
    await flushPromises()

    expect(wrapper.findComponent('.prompt-dialog-stub').props('twinLlmProvider')).toBe('ollama')
  })

  it('does not open a debate reply on a canvas the user has switched to', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.debates = [{ id: 'debate-1', source_tile_ids: [], position: { x: 0, y: 0 } }]
    const wrapper = mountContainer()
    await flushPromises()

    wrapper.findComponent(DebateNode).vm.$emit('reply', 'debate-1')
    await wrapper.setProps({ sessionId: 'session-2' })
    await flushPromises()

    expect(wrapper.find('.prompt-dialog-stub').exists()).toBe(false)
  })

  it('draws each edge from the right side of its source to the left side of its target', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    const at = (x, y) => ({ x, y, width: 100, height: 40 })
    store.promptTiles = [
      { ...promptTile('root'), position: at(0, 0), responses: { m: { position: at(200, 100) } } },
      { ...promptTile('child'), position: at(400, 0), parent_tile_id: 'root', parent_model_id: 'm', responses: {} }
    ]
    store.debates = [{ id: 'debate-1', source_tile_ids: ['root'], participating_models: ['m'], position: at(400, 300) }]
    const wrapper = mountContainer()
    await flushPromises()

    expect(wrapper.findAll('.edges-layer path').map(path => path.attributes('d'))).toEqual([
      'M 100 20 C 150 20, 150 120, 200 120',
      'M 300 120 C 350 120, 350 20, 400 20',
      'M 300 120 C 350 120, 350 320, 400 320'
    ])
  })

  it('leaves no click listener behind when the canvas is left while presets load', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    const listeners = new Set()
    const add = vi.spyOn(document, 'addEventListener').mockImplementation((type, fn) => { if (type === 'click') listeners.add(fn) })
    const remove = vi.spyOn(document, 'removeEventListener').mockImplementation((_type, fn) => { listeners.delete(fn) })
    try {
      const wrapper = mountContainer()
      wrapper.unmount()
      await flushPromises()

      expect(add).toHaveBeenCalledWith('click', expect.any(Function))
      expect(listeners.size).toBe(0)
    } finally {
      add.mockRestore()
      remove.mockRestore()
    }
  })

  it('shows why a debate between local and cloud answers was refused', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.debates = [{ id: 'debate-1', source_tile_ids: [], position: { x: 0, y: 0 } }]
    store.continueDebate.mockRejectedValueOnce(new Error('Pick answers from one runtime'))
    const wrapper = mountContainer()
    await flushPromises()

    wrapper.findComponent(DebateNode).vm.$emit('continue', 'debate-1', 'Go on')
    await flushPromises()

    expect(toastError.mock.calls).toEqual([['Pick answers from one runtime']])
  })

  it('gives typed text back when an inline follow-up or branch is not sent', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: false, is_configured: false })
    store.promptTiles = [promptTile('tile-1')]
    const wrapper = mountContainer()
    await flushPromises()
    const node = wrapper.findComponent(LLMNode)
    const restore = vi.fn()

    node.vm.$emit('follow-up', { tileId: 'tile-1', modelId: 'openai/gpt-4o', prompt: 'More' }, restore)
    await flushPromises()
    expect(store.sendPrompt).not.toHaveBeenCalled()
    expect(restore).toHaveBeenCalledTimes(1)

    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.sendPrompt.mockRejectedValueOnce('backend refused')
    node.vm.$emit('branch', 'tile-1', 'openai/gpt-4o', 'More', 'compact', ['openai/gpt-4o'], restore)
    await flushPromises()
    expect(restore).toHaveBeenCalledTimes(2)

    node.vm.$emit('branch', 'tile-1', 'openai/gpt-4o', 'More', 'compact', ['openai/gpt-4o'], restore)
    await flushPromises()
    expect(store.sendPrompt).toHaveBeenCalledTimes(2)
    expect(restore).toHaveBeenCalledTimes(2)
  })

  it('tells the user when a regenerate fails', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [promptTile('tile-1')]
    store.regenerateResponse.mockRejectedValueOnce('rate limit exceeded')
    const wrapper = mountContainer()
    await flushPromises()

    wrapper.findComponent(LLMNode).vm.$emit('regenerate', { tileId: 'tile-1', modelId: 'openai/gpt-4o' })
    await flushPromises()

    expect(toastError.mock.calls).toEqual([['rate limit exceeded']])
  })

  it('moves the view to a newly added prompt, but not on load, delete or a session switch', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    const live = reactive(store)
    store.promptTiles = [promptTile('tile-1')]
    const wrapper = mountContainer()
    await flushPromises()
    const view = () => wrapper.find('.canvas-content').attributes('style')
    const before = view()

    live.promptTiles = [...live.promptTiles, { ...promptTile('tile-2'), position: { x: 0, y: 5000, width: 400, height: 300 } }]
    await flushPromises()
    const panned = view()
    expect(panned).not.toBe(before)

    live.promptTiles = live.promptTiles.slice(1)
    await flushPromises()
    live.currentSession = { ...live.currentSession, id: 'session-2' }
    live.promptTiles = [promptTile('a'), promptTile('b'), promptTile('c')]
    await flushPromises()
    expect(view()).toBe(panned)
  })

  it('drops the selection and open dialogs when another canvas is opened', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [promptTile('tile-1', ['model-a', 'model-b'])]
    const wrapper = mountContainer()
    await flushPromises()
    for (const node of wrapper.findAll('.llm-node-stub')) await node.trigger('click')
    await wrapper.find('[data-guide="canvas-prompt-btn"]').trigger('click')
    wrapper.findComponent(PromptNode).vm.$emit('delete', 'tile-1')
    await flushPromises()
    expect(wrapper.text()).toContain('Debate (2)')
    expect(wrapper.find('.prompt-dialog-stub').exists()).toBe(true)

    await wrapper.setProps({ sessionId: 'session-2' })
    await flushPromises()

    expect(wrapper.text()).not.toContain('Debate (2)')
    expect(wrapper.text()).not.toContain('Clear Selection')
    expect(wrapper.find('.prompt-dialog-stub').exists()).toBe(false)
    expect(wrapper.findComponent(ConfirmDialog).props('visible')).toBe(false)
  })

  it('stops offering a debate for answers that no longer exist', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [promptTile('tile-1', ['model-a', 'model-b'])]
    const wrapper = mountContainer()
    await flushPromises()
    for (const node of wrapper.findAll('.llm-node-stub')) await node.trigger('click')
    expect(wrapper.text()).toContain('Debate (2)')

    reactive(store).promptTiles = []
    await flushPromises()

    expect(wrapper.text()).not.toContain('Debate (2)')
    expect(wrapper.text()).not.toContain('Clear Selection')
  })

  it('loads saved presets from settings and passes them into the prompt dialog', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    getSettings.mockResolvedValue({
      smart_web_search: true,
      canvas_model_presets: [
        { id: 'preset-1', name: 'Quality', model_ids: ['openai/gpt-4o'] }
      ]
    })

    const wrapper = mountContainerWithPresetPromptStub()
    await flushPromises()

    await wrapper.find('[data-guide="canvas-prompt-btn"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('.preset-count').text()).toBe('1')
  })

  it('persists a created preset through settings updates', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })

    const wrapper = mountContainerWithPresetPromptStub()
    await flushPromises()

    await wrapper.find('[data-guide="canvas-prompt-btn"]').trigger('click')
    await flushPromises()
    await wrapper.find('.create-preset-stub').trigger('click')
    await flushPromises()

    expect(updateSettings).toHaveBeenCalledWith({
      canvas_model_presets: [
        expect.objectContaining({
          name: 'Fast trio',
          model_ids: ['openai/gpt-4o']
        })
      ]
    })
    expect(toastSuccess.mock.calls).toEqual([['Saved preset "Fast trio"', 2500]])
  })

  it('persists preset model updates through settings updates', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    getSettings.mockResolvedValue({
      smart_web_search: true,
      canvas_model_presets: [
        { id: 'preset-1', name: 'Quality', model_ids: ['anthropic/claude-3.5-sonnet'] }
      ]
    })

    const wrapper = mountContainerWithPresetPromptStub()
    await flushPromises()

    await wrapper.find('[data-guide="canvas-prompt-btn"]').trigger('click')
    await flushPromises()
    await wrapper.find('.update-preset-stub').trigger('click')
    await flushPromises()

    expect(updateSettings).toHaveBeenCalledWith({
      canvas_model_presets: [
        {
          id: 'preset-1',
          name: 'Quality',
          model_ids: ['openai/gpt-4o']
        }
      ]
    })
    expect(toastSuccess.mock.calls).toEqual([['Updated preset "Quality"', 2500]])
    expect(wrapper.text()).not.toContain('Updated preset "Quality"')
  })

  it('records accept and reject feedback for a completed selected response', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [
      {
        id: 'tile-1',
        prompt: 'Prompt',
        web_search: false,
        responses: {
          'openai/gpt-4o': {
            status: 'completed',
            content: 'Answer',
            model_name: 'GPT-4o',
            position: { x: 320, y: 40, width: 280, height: 200 }
          }
        },
        position: { x: 40, y: 40, width: 200, height: 120 }
      }
    ]

    const wrapper = mountContainer()
    await flushPromises()
    await wrapper.find('.llm-node-stub').trigger('click')
    await openTwinActions(wrapper)
    await wrapper.findAll('button').find(button => button.text() === 'Matches Me').trigger('click')
    await submitTwinForm(wrapper, { note: ' fits my workflow ' })

    expect(store.recordPreferenceFeedback).toHaveBeenCalledWith(
      'tile-1',
      'openai/gpt-4o',
      'accept',
      'fits my workflow'
    )

    await wrapper.find('.llm-node-stub').trigger('click')
    await openTwinActions(wrapper)
    await wrapper.findAll('button').find(button => button.text() === 'Not Me').trigger('click')
    await submitTwinForm(wrapper)

    expect(store.recordPreferenceFeedback).toHaveBeenCalledWith(
      'tile-1',
      'openai/gpt-4o',
      'reject',
      null
    )
    expect(wrapper.find('.twin-feedback-form').exists()).toBe(false)
    // Only a typed reason makes a case, which counts after a review.
    expect(toastSuccess.mock.calls.map(([text]) => text)).toEqual([
      'Recorded that GPT-4o matches you. Your reason is waiting for review in the Twin workspace.',
      'Recorded that GPT-4o does not match you.'
    ])
  })

  it('records nothing when the feedback form is cancelled', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [promptTile('tile-1')]
    const wrapper = mountContainer()
    await flushPromises()
    await wrapper.find('.llm-node-stub').trigger('click')
    await openTwinActions(wrapper)
    await wrapper.findAll('button').find(button => button.text() === 'Matches Me').trigger('click')

    await wrapper.findAll('button').find(button => button.text() === 'Cancel').trigger('click')
    await flushPromises()

    expect(wrapper.find('.twin-feedback-form').exists()).toBe(false)
    expect(store.recordPreferenceFeedback).not.toHaveBeenCalled()
  })

  it('keeps the typed text in the feedback form when saving fails', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [promptTile('tile-1')]
    store.captureInsight.mockRejectedValueOnce('disk full')
    const wrapper = mountContainer()
    await flushPromises()
    await openTwinActions(wrapper)
    await wrapper.findAll('button').find(button => button.text() === 'Capture Insight').trigger('click')

    expect(wrapper.find('.twin-feedback-save').attributes('disabled')).toBeDefined()
    await submitTwinForm(wrapper, { kind: 'preference', content: 'I prefer short memos.' })

    expect(wrapper.find('.twin-feedback-form').text()).toContain('disk full')
    expect(wrapper.find('.twin-feedback-form [name="content"]').element.value).toBe('I prefer short memos.')

    await submitTwinForm(wrapper)
    expect(store.captureInsight).toHaveBeenCalledTimes(2)
    expect(store.captureInsight).toHaveBeenLastCalledWith('preference', 'I prefer short memos.', { rationale: null, response: null })
    expect(wrapper.find('.twin-feedback-form').exists()).toBe(false)
  })

  it('saves the sentence the user types as a Decision Mirror insight, not the model answer', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [promptTile('tile-1')]
    const wrapper = mountContainer()
    await flushPromises()

    wrapper.findComponent(LLMNode).vm.$emit('decision-feedback', {
      tileId: 'tile-1', modelId: 'openai/gpt-4o', action: 'save_insight'
    })
    await flushPromises()
    expect(store.captureInsight).not.toHaveBeenCalled()

    await submitTwinForm(wrapper, { content: 'I decide by reversibility first.' })
    expect(store.captureInsight).toHaveBeenCalledWith('reasoning_pattern', 'I decide by reversibility first.', {
      rationale: null,
      response: { tile_id: 'tile-1', model_id: 'openai/gpt-4o' }
    })
  })

  it('records correction feedback for a completed selected response', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [
      {
        id: 'tile-1',
        prompt: 'Prompt',
        web_search: false,
        responses: {
          'openai/gpt-4o': {
            status: 'completed',
            content: 'Answer',
            model_name: 'GPT-4o',
            position: { x: 320, y: 40, width: 280, height: 200 }
          }
        },
        position: { x: 40, y: 40, width: 200, height: 120 }
      }
    ]

    const wrapper = mountContainer()
    await flushPromises()
    await wrapper.find('.llm-node-stub').trigger('click')
    await openTwinActions(wrapper)
    await wrapper.findAll('button').find(button => button.text() === 'Correct').trigger('click')
    await submitTwinForm(wrapper, {
      content: 'The correct value is local only.',
      note: 'The answer assumed cloud state.'
    })

    expect(store.recordCorrectionFeedback).toHaveBeenCalledWith(
      'tile-1',
      'openai/gpt-4o',
      'The correct value is local only.',
      'The answer assumed cloud state.'
    )
  })

  it('records rank feedback for completed selected responses', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [
      {
        id: 'tile-1',
        prompt: 'Prompt',
        web_search: false,
        responses: {
          'openai/gpt-4o': {
            status: 'completed',
            content: 'Answer A',
            model_name: 'GPT-4o',
            position: { x: 320, y: 40, width: 280, height: 200 }
          },
          'anthropic/claude-3.5-sonnet': {
            status: 'completed',
            content: 'Answer B',
            model_name: 'Claude',
            position: { x: 320, y: 260, width: 280, height: 200 }
          }
        },
        position: { x: 40, y: 40, width: 200, height: 120 }
      }
    ]

    const wrapper = mountContainer()
    await flushPromises()
    const nodes = wrapper.findAll('.llm-node-stub')
    await nodes[0].trigger('click')
    await nodes[1].trigger('click')
    await openTwinActions(wrapper)
    await wrapper.findAll('button').find(button => button.text() === 'Rank Selection').trigger('click')
    expect(wrapper.find('.twin-feedback-form').text()).toContain('1. GPT-4o\n2. Claude')
    await submitTwinForm(wrapper, { note: 'A is closer to my thinking' })

    expect(store.recordSelectionRanking).toHaveBeenCalledWith(
      [
        { tile_id: 'tile-1', model_id: 'openai/gpt-4o' },
        { tile_id: 'tile-1', model_id: 'anthropic/claude-3.5-sonnet' }
      ],
      'A is closer to my thinking'
    )
    expect(toastSuccess.mock.calls[0][0]).toContain('waiting for review')
  })

  function promptTile(id, modelIds = ['openai/gpt-4o']) {
    return {
      id,
      prompt: 'Parent prompt',
      web_search: false,
      responses: Object.fromEntries(modelIds.map(modelId => [modelId, {
        status: 'completed',
        content: 'Answer',
        model_name: modelId,
        position: { x: 320, y: 40, width: 280, height: 200 }
      }])),
      position: { x: 40, y: 40, width: 200, height: 120 }
    }
  }

  // tauri-plugin-dialog replaces window.confirm with an async function, so it never blocks.
  it.each([
    ['prompt', PromptNode, ['tile-1'], 'deleteTile', ['tile-1']],
    ['response', LLMNode, [{ tileId: 'tile-1', modelId: 'openai/gpt-4o' }], 'deleteResponse', ['tile-1', 'openai/gpt-4o']],
    ['debate', DebateNode, ['debate-1'], 'deleteTile', ['debate-1']]
  ])('deletes a %s only after the user confirms', async (_kind, node, eventArgs, action, actionArgs) => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    vi.stubGlobal('confirm', async () => false)
    store.promptTiles = [promptTile('tile-1')]
    store.debates = [{ id: 'debate-1', source_tile_ids: [], position: { x: 0, y: 0 } }]
    const wrapper = mountContainer()
    await flushPromises()
    const dialog = wrapper.findComponent(ConfirmDialog)

    wrapper.findComponent(node).vm.$emit('delete', ...eventArgs)
    await flushPromises()
    expect(store[action]).not.toHaveBeenCalled()
    expect(dialog.props('visible')).toBe(true)

    dialog.vm.$emit('cancel')
    await flushPromises()
    expect(store[action]).not.toHaveBeenCalled()
    expect(dialog.props('visible')).toBe(false)

    wrapper.findComponent(node).vm.$emit('delete', ...eventArgs)
    await flushPromises()
    dialog.vm.$emit('confirm')
    await flushPromises()
    expect(store[action]).toHaveBeenCalledTimes(1)
    expect(store[action]).toHaveBeenCalledWith(...actionArgs)
    expect(dialog.props('visible')).toBe(false)
    vi.unstubAllGlobals()
  })

  it('tells the user when a confirmed delete fails', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [promptTile('tile-1')]
    store.deleteTile.mockRejectedValueOnce('disk full')
    const wrapper = mountContainer()
    await flushPromises()

    wrapper.findComponent(PromptNode).vm.$emit('delete', 'tile-1')
    await flushPromises()
    wrapper.findComponent(ConfirmDialog).vm.$emit('confirm')
    await flushPromises()

    expect(toastError.mock.calls).toEqual([['Failed to delete prompt: disk full']])
  })

  it('keeps a reply dialog opened while an earlier reply is still streaming', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.debates = ['first', 'second'].map(id => ({ id, source_tile_ids: [], position: { x: 0, y: 0 } }))
    let finishFirst
    store.sendPrompt.mockImplementationOnce(({ onAccepted }) => {
      onAccepted()
      return new Promise(resolve => { finishFirst = resolve })
    })
    const wrapper = mountContainer()
    await flushPromises()

    wrapper.findAllComponents(DebateNode)[0].vm.$emit('reply', 'first')
    await flushPromises()
    await wrapper.find('.submit-stub').trigger('click')
    await flushPromises()
    expect(wrapper.find('.prompt-dialog-stub').exists()).toBe(false)
    wrapper.findAllComponents(DebateNode)[1].vm.$emit('reply', 'second')
    finishFirst()
    await flushPromises()
    await wrapper.find('.submit-stub').trigger('click')
    await flushPromises()

    expect(store.sendPrompt.mock.calls.map(([request]) => request.parentDebateId)).toEqual(['first', 'second'])
  })

  it('a prompt rejected after another canvas was opened leaves the new dialog alone', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    let reject
    store.sendPrompt.mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail }))
    const wrapper = mountContainer()
    await flushPromises()
    const newPrompt = wrapper.find('[data-guide="canvas-prompt-btn"]')
    await newPrompt.trigger('click')
    await flushPromises()
    await wrapper.find('.submit-stub').trigger('click')
    await flushPromises()
    expect(wrapper.findComponent('.prompt-dialog-stub').props('sending')).toBe(true)

    await wrapper.setProps({ sessionId: 'session-2' })
    await flushPromises()
    await newPrompt.trigger('click')
    await flushPromises()
    reject(new Error('disk full'))
    await flushPromises()

    expect(wrapper.findComponent('.prompt-dialog-stub').props()).toMatchObject({ sending: false, error: '' })
    expect(toastError.mock.calls).toEqual([['disk full']])
  })

  it('keeps a rejected decision in the dialog with its error', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: false, is_configured: false })
    getStatus.mockResolvedValue({ smart_web_search: true, twin_llm_provider: 'ollama', ollama_model: 'llama3.1:8b' })
    getConstitutionSetup.mockResolvedValue({ twin_name: 'Alex Chen', twin_role: 'founder' })
    let reject
    store.sendPrompt
      .mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail }))
      .mockImplementationOnce(({ onAccepted }) => { onAccepted(); return new Promise(() => {}) })
    const wrapper = mountContainer({ PromptDialog: false })
    await flushPromises()
    await wrapper.find('[data-guide="canvas-prompt-btn"]').trigger('click')
    await flushPromises()

    const dialog = wrapper.findComponent({ name: 'PromptDialog' })
    const button = text => dialog.findAll('button').find(b => b.text().startsWith(text))
    await button('Decision').trigger('click')
    const typed = ['Move to Berlin?', 'Move\nStay', 'A year of rent', 'Move', '2027-01-31']
    const fields = () => [dialog.find('#prompt'), ...dialog.findAll('.decision-fields textarea, .decision-fields input')]
    expect(fields()).toHaveLength(typed.length)
    for (const [index, value] of typed.entries()) await fields()[index].setValue(value)

    const send = button('Run Decision Mirror')
    await send.trigger('click')
    await flushPromises()
    expect(send.text()).toBe('Sending...')
    expect(send.attributes('disabled')).toBeDefined()
    expect(button('Cancel').attributes('disabled')).toBeDefined()
    await dialog.find('#prompt').trigger('keydown', { key: 'Enter', ctrlKey: true })
    await dialog.find('.base-modal-overlay').trigger('click')
    expect(store.sendPrompt).toHaveBeenCalledTimes(1)
    expect(dialog.exists()).toBe(true)

    reject(new Error('disk full'))
    await flushPromises()
    expect(dialog.find('[role="alert"]').text()).toBe('disk full')
    expect(toastError).not.toHaveBeenCalled()
    expect(fields().map(field => field.element.value)).toEqual(typed)

    await send.trigger('click')
    await flushPromises()
    expect(store.sendPrompt.mock.calls[1][0].decisionMetadata).toEqual({
      decision: 'Move to Berlin?', options: ['Move', 'Stay'], stakes: 'A year of rent', initial_leaning: 'Move', review_date: '2027-01-31'
    })
    expect(wrapper.findComponent({ name: 'PromptDialog' }).exists()).toBe(false)
  })

  it('sends two quick inline follow-ups to their own parents', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [promptTile('first-parent'), promptTile('second-parent')]
    const wrapper = mountContainer()
    await flushPromises()

    for (const node of wrapper.findAllComponents(LLMNode)) {
      node.vm.$emit('follow-up', { tileId: node.props('tileId'), modelId: 'openai/gpt-4o', prompt: 'More' })
    }
    await flushPromises()

    expect(store.sendPrompt.mock.calls.map(([request]) => request.parentTileId)).toEqual(['first-parent', 'second-parent'])
  })

  it('closes the add-model dialog at once and reports a later failure', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [promptTile('tile-1')]
    let failAdd
    store.addModelToTile.mockImplementationOnce(() => new Promise((_resolve, reject) => { failAdd = reject }))
    const wrapper = mountContainerWithAddModelPromptStub()
    await flushPromises()
    await wrapper.find('.prompt-add-model-stub').trigger('click')
    await flushPromises()
    await wrapper.find('.add-local-model-submit').trigger('click')
    await flushPromises()

    expect(store.addModelToTile).toHaveBeenCalledWith('tile-1', ['qwen3:14b'])
    expect(wrapper.find('.add-model-dialog-stub').exists()).toBe(false)

    failAdd('model unavailable')
    await flushPromises()
    expect(toastError.mock.calls).toEqual([['model unavailable']])
  })

  it('starting a debate frees the selection without waiting for the debate to end', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.promptTiles = [promptTile('tile-1', ['model-a', 'model-b'])]
    store.startDebate.mockImplementationOnce(() => new Promise(() => {}))
    const wrapper = mountContainer()
    await flushPromises()
    for (const node of wrapper.findAll('.llm-node-stub')) await node.trigger('click')
    const debateButton = () => wrapper.findAll('button').find(button => button.text().startsWith('Debate ('))
    await debateButton().trigger('click')
    await flushPromises()

    expect(store.startDebate).toHaveBeenCalledWith(['tile-1'], ['model-a', 'model-b'])
    expect(debateButton()).toBeUndefined()
  })

  it('explains a canvas that cannot be opened and links back to the list', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    store.currentSession = null
    store.sessionLoadFailed = true
    const wrapper = mountContainer()
    await flushPromises()

    const notice = wrapper.find('[role="alert"]')
    expect(notice.text()).toContain('This canvas could not be opened')
    expect(notice.findComponent(RouterLinkStub).props('to')).toBe('/canvas')
    expect(toastError).not.toHaveBeenCalled()
  })

  it('saves the outgoing viewport to its own session when the store already holds the new one', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    const wrapper = mountContainer()
    await flushPromises()

    reactive(store).currentSession = { ...store.currentSession, id: 'session-2', viewport: { x: 5, y: 5, zoom: 2 } }
    await wrapper.setProps({ sessionId: 'session-2' })
    await flushPromises()
    expect(store.updateViewport.mock.calls).toEqual([['session-1', { x: 0, y: 0, zoom: 1 }]])

    wrapper.unmount()
    expect(store.updateViewport).toHaveBeenLastCalledWith('session-2', { x: 5, y: 5, zoom: 2 })
  })

  it('does not save a viewport for a session that never loaded', async () => {
    getOpenRouterStatus.mockResolvedValue({ has_key: true, is_configured: true })
    const wrapper = mountContainer()
    await flushPromises()

    await wrapper.setProps({ sessionId: 'slow-session' })
    await wrapper.setProps({ sessionId: 'session-3' })
    await flushPromises()

    expect(store.updateViewport.mock.calls.map(call => call[0])).toEqual(['session-1'])
  })
})
