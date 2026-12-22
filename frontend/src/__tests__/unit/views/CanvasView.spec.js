import { describe, it, expect, beforeEach, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import CanvasView from '@/views/CanvasView.vue'

const { push, loadSessions, loadSession, loadModels, createSession, deleteSession, toastError, updateSettings, setTheme } = vi.hoisted(() => ({
  push: vi.fn(),
  loadSessions: vi.fn().mockResolvedValue(),
  loadSession: vi.fn().mockResolvedValue(),
  loadModels: vi.fn().mockResolvedValue(),
  createSession: vi.fn(),
  deleteSession: vi.fn().mockResolvedValue(),
  toastError: vi.fn(),
  updateSettings: vi.fn().mockResolvedValue({}),
  setTheme: vi.fn()
}))

vi.mock('vue-router', () => ({
  useRoute: () => ({
    params: { id: 'session-1' }
  }),
  useRouter: () => ({
    push
  }),
  RouterLink: {
    props: ['to'],
    template: '<a><slot /></a>'
  }
}))

vi.mock('@/stores/canvas', () => ({
  useCanvasStore: () => ({
    sessions: [],
    loading: false,
    loadSessions,
    loadSession,
    loadModels,
    createSession,
    deleteSession
  })
}))

vi.mock('@/composables/useToast', () => ({ useToast: () => ({ error: toastError }) }))

vi.mock('@/stores/theme', () => ({
  useThemeStore: () => ({
    theme: 'dark',
    setTheme
  })
}))

vi.mock('@/api/client', () => ({
  isDesktopApp: () => true,
  settings: {
    update: updateSettings
  }
}))

describe('CanvasView', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  it('names the canvas list and the canvas delete when they fail', async () => {
    loadSessions.mockRejectedValueOnce(new Error('file is locked'))
    deleteSession.mockRejectedValueOnce(new Error('disk full'))
    const wrapper = mount(CanvasView, {
      global: {
        stubs: {
          RouterLink: { template: '<a><slot /></a>' },
          CanvasContainer: { template: '<div />' },
          SettingsModal: { template: '<div />' },
          ConfirmDialog: { emits: ['confirm'], template: '<button class="confirm-stub" @click="$emit(\'confirm\')" />' }
        }
      }
    })
    await flushPromises()
    expect(toastError.mock.calls).toEqual([['Failed to load canvases: file is locked']])

    await wrapper.find('.confirm-stub').trigger('click')
    await flushPromises()
    expect(toastError).toHaveBeenLastCalledWith('Failed to delete canvas: disk full')
  })

  it('says why a canvas could not be created and keeps the dialog open', async () => {
    createSession.mockRejectedValueOnce(new Error('disk full'))
    const wrapper = mount(CanvasView, {
      global: { stubs: { CanvasContainer: true, SettingsModal: true, ConfirmDialog: true } }
    })
    await flushPromises()
    await wrapper.find('[data-guide="canvas-new-btn"]').trigger('click')
    await wrapper.find('#sessionTitle').setValue('Pricing')
    await wrapper.find('.dialog-footer .btn-primary').trigger('click')
    await flushPromises()

    expect(toastError.mock.calls).toEqual([['Failed to create canvas: disk full']])
    expect(wrapper.find('#sessionTitle').element.value).toBe('Pricing')
  })

  it('shows a settings button in the canvas sidebar header', async () => {
    const wrapper = mount(CanvasView, {
      global: {
        stubs: {
          RouterLink: { template: '<a><slot /></a>' },
          CanvasContainer: { template: '<div class="canvas-container-stub" />' },
          SettingsModal: { template: '<div class="settings-modal-stub" />' },
          ConfirmDialog: { template: '<div />' }
        }
      }
    })

    await flushPromises()

    expect(wrapper.find('[data-guide="canvas-settings-btn"]').exists()).toBe(true)
  })

  it('opens the existing settings modal when the canvas settings button is clicked', async () => {
    const wrapper = mount(CanvasView, {
      global: {
        stubs: {
          RouterLink: { template: '<a><slot /></a>' },
          CanvasContainer: { template: '<div class="canvas-container-stub" />' },
          SettingsModal: {
            props: ['modelValue', 'isSetup'],
            template: '<div class="settings-modal-stub">{{ modelValue }}</div>'
          },
          ConfirmDialog: { template: '<div />' }
        }
      }
    })

    await flushPromises()
    await wrapper.find('[data-guide="canvas-settings-btn"]').trigger('click')

    expect(wrapper.find('.settings-modal-stub').text()).toContain('true')
  })

  it('does not reload models after unrelated settings saves', async () => {
    const wrapper = mount(CanvasView, {
      global: {
        stubs: {
          RouterLink: { template: '<a><slot /></a>' },
          CanvasContainer: { template: '<div class="canvas-container-stub" />' },
          SettingsModal: {
            emits: ['saved'],
            template: '<button class="settings-modal-stub" @click="$emit(\'saved\', { modelSourceChanged: false })" />'
          },
          ConfirmDialog: { template: '<div />' }
        }
      }
    })

    await flushPromises()
    loadModels.mockClear()
    await wrapper.find('.settings-modal-stub').trigger('click')

    expect(loadModels).not.toHaveBeenCalled()
  })

  it('reloads models after settings saves that change model source', async () => {
    const wrapper = mount(CanvasView, {
      global: {
        stubs: {
          RouterLink: { template: '<a><slot /></a>' },
          CanvasContainer: { template: '<div class="canvas-container-stub" />' },
          SettingsModal: {
            emits: ['saved'],
            template: '<button class="settings-modal-stub" @click="$emit(\'saved\', { modelSourceChanged: true })" />'
          },
          ConfirmDialog: { template: '<div />' }
        }
      }
    })

    await flushPromises()
    loadModels.mockClear()
    await wrapper.find('.settings-modal-stub').trigger('click')

    expect(loadModels).toHaveBeenCalledTimes(1)
  })

  it('persists the canvas theme toggle into settings', async () => {
    const wrapper = mount(CanvasView, {
      global: {
        stubs: {
          RouterLink: { template: '<a><slot /></a>' },
          CanvasContainer: { template: '<div class="canvas-container-stub" />' },
          SettingsModal: { template: '<div class="settings-modal-stub" />' },
          ConfirmDialog: { template: '<div />' }
        }
      }
    })

    await flushPromises()
    await wrapper.find('[title="Toggle Theme"]').trigger('click')
    await flushPromises()

    expect(setTheme).toHaveBeenCalledWith('light')
    expect(updateSettings).toHaveBeenCalledWith({ theme: 'light' })
  })
})
