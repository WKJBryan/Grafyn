import { describe, it, expect, vi, beforeEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import SettingsModal from '@/components/SettingsModal.vue'

const { settingsGet, settingsStatus, settingsUpdate, pickVaultFolder, validateOpenRouterKey, listOllamaModels, getModels, getMcpStatus, themeStore, toast, routerPush } = vi.hoisted(() => ({
  settingsGet: vi.fn(),
  settingsStatus: vi.fn(),
  settingsUpdate: vi.fn(),
  pickVaultFolder: vi.fn(),
  validateOpenRouterKey: vi.fn(),
  listOllamaModels: vi.fn(),
  getModels: vi.fn(),
  getMcpStatus: vi.fn(),
  themeStore: {
    setTheme: vi.fn()
  },
  toast: {
    warning: vi.fn(),
    error: vi.fn()
  },
  routerPush: vi.fn()
}))

vi.mock('@/api/client', () => ({
  settings: {
    get: settingsGet,
    getOpenRouterStatus: settingsStatus,
    update: settingsUpdate,
    pickVaultFolder,
    validateOpenRouterKey,
    listOllamaModels
  },
  mcp: {
    getStatus: getMcpStatus
  },
  canvas: {
    getModels
  },
  isDesktopApp: () => true
}))

vi.mock('@/composables/useToast', () => ({
  useToast: () => toast
}))

vi.mock('@/stores/theme', () => ({
  useThemeStore: () => themeStore
}))

vi.mock('vue-router', () => ({
  useRouter: () => ({
    push: routerPush
  })
}))

describe('SettingsModal', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    settingsGet.mockResolvedValue({
      vault_path: 'C:\\Vault',
      theme: 'system',
      llm_model: 'openai/gpt-4o',
      twin_llm_provider: 'openrouter',
      ollama_base_url: 'http://localhost:11434',
      ollama_model: '',
      smart_web_search: true,
      background_link_discovery_enabled: true
    })
    settingsStatus.mockResolvedValue({ has_key: true })
    listOllamaModels.mockResolvedValue([
      { id: 'llama3.1:8b', name: 'llama3.1:8b', provider: 'Ollama' }
    ])
    getModels.mockResolvedValue([])
    getMcpStatus.mockResolvedValue({ available: false, config_snippet: '' })
    themeStore.setTheme.mockReset()
    window.matchMedia = vi.fn().mockReturnValue({
      matches: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn()
    })
  })

  it('labels the toggle as Canvas Web Search and explains the default-on behavior', async () => {
    const wrapper = mount(SettingsModal, {
      props: {
        modelValue: true,
        isSetup: false
      }
    })

    await flushPromises()

    expect(wrapper.text()).toContain('Canvas Web Search')
    expect(wrapper.text()).toContain('Turn live web search on by default for normal Canvas prompts')
    expect(wrapper.text()).toContain('On by default')
    expect(wrapper.text()).not.toContain('Smart Web Search')
  })

  it('shows a masked stored key in the input instead of looking empty', async () => {
    const wrapper = mount(SettingsModal, {
      props: {
        modelValue: true,
        isSetup: false
      }
    })

    await flushPromises()

    const input = wrapper.find('.key-input')
    expect(input.element.value).toBe('sk-or-v1-stored-key')
    expect(wrapper.text()).toContain('An API key is already stored securely')
  })

  it('allows clearing a stored API key by saving an empty value', async () => {
    const wrapper = mount(SettingsModal, {
      props: {
        modelValue: true,
        isSetup: false
      }
    })

    await flushPromises()

    const input = wrapper.find('.key-input')
    await input.setValue('')
    await input.trigger('blur')
    await flushPromises()

    expect(wrapper.text()).toContain('Saving now will remove your stored OpenRouter API key')

    await wrapper.find('.save-btn').trigger('click')

    expect(settingsUpdate).toHaveBeenCalledWith(expect.objectContaining({
      openrouter_api_key: ''
    }))
  })

  it('reverts the previewed theme when the user cancels', async () => {
    const wrapper = mount(SettingsModal, {
      props: {
        modelValue: true,
        isSetup: false
      }
    })

    await flushPromises()

    await wrapper.find('input[value="dark"]').setValue()
    await flushPromises()

    expect(themeStore.setTheme).toHaveBeenLastCalledWith('dark')

    await wrapper.find('.cancel-btn').trigger('click')
    await flushPromises()

    expect(themeStore.setTheme).toHaveBeenLastCalledWith('light')
    expect(wrapper.emitted('update:modelValue')?.at(-1)).toEqual([false])
  })

  it('persists background link discovery settings', async () => {
    const wrapper = mount(SettingsModal, {
      props: {
        modelValue: true,
        isSetup: false
      }
    })

    await flushPromises()

    expect(wrapper.text()).not.toContain('reranking')
    const checkboxes = wrapper.findAll('input[type="checkbox"]')
    await checkboxes.at(2).setValue(false)
    await wrapper.find('.save-btn').trigger('click')

    expect(settingsUpdate).toHaveBeenCalledWith(expect.objectContaining({
      background_link_discovery_enabled: false
    }))
    expect(settingsUpdate).toHaveBeenCalledWith(expect.not.objectContaining({
      background_link_discovery_llm_enabled: expect.anything()
    }))
  })

  it('does not send an unchanged vault path on normal settings saves', async () => {
    const wrapper = mount(SettingsModal, {
      props: {
        modelValue: true,
        isSetup: false
      }
    })

    await flushPromises()
    await wrapper.find('.save-btn').trigger('click')

    expect(settingsUpdate).toHaveBeenCalledWith(expect.not.objectContaining({
      vault_path: expect.anything()
    }))
    expect(wrapper.emitted('saved')[0][0]).toMatchObject({
      vaultPathChanged: false,
      modelSourceChanged: false
    })
  })

  it('asks before a vault switch and saves nothing when the user declines', async () => {
    const beforeVaultSwitch = vi.fn().mockResolvedValue(false)
    const wrapper = mount(SettingsModal, {
      props: { modelValue: true, isSetup: false, beforeVaultSwitch }
    })
    await flushPromises()

    await wrapper.find('.vault-input').setValue('D:\\Other')
    await wrapper.find('.save-btn').trigger('click')
    await flushPromises()
    expect(settingsUpdate).not.toHaveBeenCalled()
    expect(wrapper.emitted('saved')).toBeUndefined()

    beforeVaultSwitch.mockResolvedValue(true)
    await wrapper.find('.save-btn').trigger('click')
    await flushPromises()
    expect(settingsUpdate).toHaveBeenCalledWith(expect.objectContaining({ vault_path: 'D:\\Other' }))
  })

  it('cannot be dismissed while a save is running', async () => {
    let resolveUpdate
    settingsUpdate.mockReturnValueOnce(new Promise((resolve) => { resolveUpdate = resolve }))
    const wrapper = mount(SettingsModal, { props: { modelValue: true, isSetup: false } })
    await flushPromises()
    await wrapper.find('.save-btn').trigger('click')

    for (const selector of ['.cancel-btn', '.close-btn', '.base-modal-overlay']) {
      await wrapper.find(selector).trigger('click')
    }
    for (const label of ['Import Content', 'Send Feedback']) {
      await wrapper.findAll('button').find((button) => button.text() === label).trigger('click')
    }
    expect(wrapper.emitted('update:modelValue')).toBeUndefined()
    expect(wrapper.emitted('open-feedback')).toBeUndefined()
    expect(routerPush).not.toHaveBeenCalled()

    resolveUpdate()
    await flushPromises()
    expect(wrapper.emitted('update:modelValue')).toEqual([[false]])
  })

  it('shows and saves the local Ollama digital twin model settings', async () => {
    settingsGet.mockResolvedValue({
      vault_path: 'C:\\Vault',
      theme: 'system',
      llm_model: 'openai/gpt-4o',
      twin_llm_provider: 'ollama',
      ollama_base_url: 'http://localhost:11434',
      ollama_model: 'llama3.1:8b',
      smart_web_search: true,
      background_link_discovery_enabled: true
    })

    const wrapper = mount(SettingsModal, {
      props: {
        modelValue: true,
        isSetup: false
      }
    })

    await flushPromises()

    expect(wrapper.text()).toContain('Digital Twin Model')
    expect(wrapper.text()).toContain('Local Ollama')
    expect(wrapper.text()).toContain('keeps Decision Mirror and twin context on this machine')
    expect(wrapper.find('.ollama-base-url-input').element.value).toBe('http://localhost:11434')
    expect(wrapper.find('.ollama-model-select').element.value).toBe('llama3.1:8b')

    await wrapper.find('.save-btn').trigger('click')

    expect(settingsUpdate).toHaveBeenCalledWith(expect.objectContaining({
      twin_llm_provider: 'ollama',
      ollama_base_url: 'http://localhost:11434',
      ollama_model: 'llama3.1:8b'
    }))
  })
})
