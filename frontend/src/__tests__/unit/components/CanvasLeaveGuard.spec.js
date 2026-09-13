import { beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import CanvasContainer from '@/components/canvas/CanvasContainer.vue'

const mocks = vi.hoisted(() => ({ noteGuard: vi.fn(), noteInsert: vi.fn(), noteSave: vi.fn(), flush: vi.fn(), updateViewport: vi.fn(), routes: {} }))
vi.mock('vue-router', () => ({
  onBeforeRouteLeave: fn => { mocks.routes.leave = fn },
  onBeforeRouteUpdate: fn => { mocks.routes.update = fn }
}))
vi.mock('@/stores/canvas', () => ({ useCanvasStore: () => {
  const tile = { id: 'tile', prompt: 'Question', position: { x: 0, y: 0, width: 200, height: 120 }, responses: { model: { status: 'completed', content: 'Answer', position: { x: 300, y: 0, width: 280, height: 200 } } } }
  return {
    currentSession: { id: 'session', title: 'Session', prompt_tiles: [tile], viewport: { x: 0, y: 0, zoom: 1 } },
    promptTiles: [tile], debates: [], availableModels: [], loading: false, error: null, streamingModels: new Set(), debateStreamingContent: {},
    loadSession: vi.fn().mockResolvedValue(), loadModels: vi.fn().mockResolvedValue(),
    updateViewport: mocks.updateViewport, updateReaderState: vi.fn(), flushPendingState: mocks.flush
  }
} }))
vi.mock('@/api/client', () => ({ settings: { get: vi.fn().mockResolvedValue({}) }, twin: {}, canvas: {}, notes: {}, zettelkasten: {}, isDesktopApp: () => false }))
vi.mock('@/composables/useToast', () => ({ useToast: () => ({ error: vi.fn(), warning: vi.fn(), success: vi.fn() }) }))
vi.mock('d3-selection', () => ({ select: () => ({ call() { return this }, transition() { return this }, duration() { return this } }) }))
vi.mock('d3-zoom', () => {
  const zoom = () => zoom
  zoom.scaleExtent = () => zoom
  zoom.filter = () => zoom
  zoom.on = () => zoom
  return { zoom: () => zoom, zoomIdentity: { translate() { return this }, scale() { return this } } }
})
vi.mock('d3-transition', () => ({}))

function mountCanvas() {
  return mount(CanvasContainer, { props: { sessionId: 'session' }, global: { stubs: {
    Teleport: true, PromptNode: true, LLMNode: true, DebateNode: true, PromptDialog: true, AddModelDialog: true,
    PinnedNotesPanel: true, BranchOptions: true, ContextReceiptView: true, GIcon: true,
    WorkingNoteWorkspace: {
      emits: ['loaded'],
      setup(_, { expose }) { expose({ guardLeave: mocks.noteGuard, insertText: mocks.noteInsert, save: mocks.noteSave }); return {} },
      template: '<div class="working-note-stub" />'
    }
  } } })
}
const dialogButton = (wrapper, label) => wrapper.findAll('.unsaved-actions button').find(button => button.text() === label)
beforeEach(() => {
  vi.clearAllMocks()
  mocks.noteGuard.mockResolvedValue(true)
  mocks.noteInsert.mockResolvedValue(true)
  mocks.noteSave.mockResolvedValue(true)
  mocks.flush.mockResolvedValue()
})

describe('Canvas leave guard', () => {
  it('does not leave or flush when the working-note guard says Stay', async () => {
    mocks.noteGuard.mockResolvedValue(false)
    const wrapper = mountCanvas()
    await flushPromises()
    expect(await wrapper.vm.guardLeave()).toBe(false)
    expect(mocks.flush).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it('preserves unsent branch drafts on Stay and clears them only after saving successfully', async () => {
    const wrapper = mountCanvas()
    await flushPromises()
    wrapper.vm.openReader('tile', 'model', 'branch')
    wrapper.vm.branchDraft = { prompt: 'Unsent reasoning', contextMode: 'full_history' }
    await flushPromises()
    const stay = wrapper.vm.guardLeave()
    await flushPromises()
    await dialogButton(wrapper, 'Stay').trigger('click')
    expect(await stay).toBe(false)
    expect(wrapper.vm.branchDraft.prompt).toBe('Unsent reasoning')
    mocks.noteSave.mockResolvedValueOnce(false)
    const failedSave = wrapper.vm.guardLeave()
    await flushPromises()
    await dialogButton(wrapper, 'Save and continue').trigger('click')
    expect(await failedSave).toBe(false)
    expect(wrapper.vm.readerDirty).toBe(true)
    const retry = wrapper.vm.guardLeave()
    await flushPromises()
    await dialogButton(wrapper, 'Save and continue').trigger('click')
    expect(await retry).toBe(true)
    expect(mocks.noteInsert).toHaveBeenCalledWith('### Unsent branch draft (tile:model)\n\nUnsent reasoning')
    expect(wrapper.vm.readerDirty).toBe(false)
    expect(mocks.flush).toHaveBeenCalled()
    wrapper.unmount()
  })
})
