import { describe, it, expect, vi, beforeEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import SettingsModal from '@/components/SettingsModal.vue'

const { settingsGet, settingsStatus, settingsUpdate, pickVaultFolder, validateOpenRouterKey, getModels, getMcpStatus, exportTwinData, themeStore, toast, routerPush } = vi.hoisted(() => ({
  settingsGet: vi.fn(),
  settingsStatus: vi.fn(),
  settingsUpdate: vi.fn(),
  pickVaultFolder: vi.fn(),
  validateOpenRouterKey: vi.fn(),
  getModels: vi.fn(),
  getMcpStatus: vi.fn(),
  exportTwinData: vi.fn(),
  themeStore: {
    setTheme: vi.fn()
  },
  toast: {
    warning: vi.fn(),
    error: vi.fn(),
    success: vi.fn()
  },
  routerPush: vi.fn()
}))

vi.mock('@/api/client', () => ({
  settings: {
    get: settingsGet,
    getOpenRouterStatus: settingsStatus,
    update: settingsUpdate,
    pickVaultFolder,
    validateOpenRouterKey
  },
  mcp: {
    getStatus: getMcpStatus
  },
  canvas: {
    getModels
  },
  twin: {
    exportData: exportTwinData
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
      smart_web_search: true
    })
    settingsStatus.mockResolvedValue({ has_key: true })
    getModels.mockResolvedValue([])
    getMcpStatus.mockResolvedValue({ available: false, config_snippet: '' })
    exportTwinData.mockResolvedValue({
      output_dir: 'C:\\TwinExports',
      self_corpus: { included_notes: 2 },
      knowledge_corpus: { included_notes: 3 },
      evidence: { count: 4 }
    })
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

  it('exports note-based twin data from Settings using frontmatter routing by default', async () => {
    const wrapper = mount(SettingsModal, {
      props: {
        modelValue: true,
        isSetup: false
      }
    })

    await flushPromises()

    expect(wrapper.text()).toContain('Personal Twin Export')
    expect(wrapper.text()).toContain('Export Note-Based Twin Data')

    await wrapper.findAll('.action-btn')[1].trigger('click')
    await flushPromises()

    expect(exportTwinData).toHaveBeenCalledWith({ routing_mode: 'frontmatter' })
    expect(wrapper.text()).toContain('Exported 2 self notes, 3 knowledge notes, and 4 evidence traces')
    expect(toast.success).toHaveBeenCalledWith('Twin export complete: 2 self, 3 knowledge, 4 evidence', 3500)
  })

  it('passes the selected routing mode and optional bundle name to twin export', async () => {
    const wrapper = mount(SettingsModal, {
      props: {
        modelValue: true,
        isSetup: false
      }
    })

    await flushPromises()

    await wrapper.find('.inline-select').setValue('heuristic')
    await wrapper.find('.inline-input').setValue('april-snapshot')
    await wrapper.findAll('.action-btn')[1].trigger('click')
    await flushPromises()

    expect(exportTwinData).toHaveBeenCalledWith({
      routing_mode: 'heuristic',
      bundle_name: 'april-snapshot'
    })
  })
})
