/**
 * Unit tests for HomeView
 *
 * Tests cover:
 * - 3-column layout rendering (TreeNav, Main, right sidebar)
 * - Navigation interactions
 * - Graph (always visible) with editor overlay
 * - Search integration
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import { createMemoryHistory, createRouter, RouterView } from 'vue-router'
import HomeView from '@/views/HomeView.vue'
import * as apiClient from '@/api/client'

// Mock theme store
vi.mock('@/stores/theme', () => ({
  useThemeStore: vi.fn(() => ({
    theme: 'dark',
    toggleTheme: vi.fn(),
  })),
}))

const { bootState } = vi.hoisted(() => ({ bootState: { ready: true } }))
vi.mock('@/stores/boot', () => ({ useBootStore: () => bootState }))

const { toastError, toastSuccess } = vi.hoisted(() => ({
  toastError: vi.fn(),
  toastSuccess: vi.fn(),
}))
vi.mock('@/composables/useToast', () => ({
  useToast: () => ({
    success: toastSuccess,
    error: toastError,
    warning: vi.fn(),
    info: vi.fn(),
    remove: vi.fn(),
    toasts: [],
  }),
}))

const { onCloseRequested } = vi.hoisted(() => ({ onCloseRequested: vi.fn() }))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ onCloseRequested }),
}))

// Mock child components
vi.mock('@/components/SearchBar.vue', () => ({
  default: {
    name: 'SearchBar',
    template: '<div class="search-bar-stub" @click="$emit(\'select\', \'note-1\')"></div>',
    emits: ['select'],
  },
}))

vi.mock('@/components/TreeNav.vue', () => ({
  default: {
    name: 'TreeNav',
    template: '<div class="tree-nav-stub" @click="$emit(\'select\', \'note-2\')"></div>',
    props: ['notes', 'selectedId'],
    emits: ['select'],
  },
}))

vi.mock('@/components/NoteEditor.vue', () => ({
  default: {
    name: 'NoteEditor',
    template: `
      <div class="note-editor-stub">
        <button class="save-btn" @click="$emit('save', note.id, { title: 'Updated' })">Save</button>
        <button class="delete-btn" @click="$emit('delete', note.id)">Delete</button>
      </div>
    `,
    props: ['note', 'saving'],
    emits: ['save', 'delete', 'navigate', 'distill-success'],
    data: () => ({ isDirty: false }),
  },
}))

vi.mock('@/components/BacklinksPanel.vue', () => ({
  default: {
    name: 'BacklinksPanel',
    template: '<div class="backlinks-panel-stub" @click="$emit(\'navigate\', \'note-3\')"></div>',
    props: ['noteId'],
    emits: ['navigate'],
  },
}))

vi.mock('@/components/GraphView.vue', () => ({
  default: {
    name: 'GraphView',
    template: '<div class="full-graph-stub" @click="$emit(\'node-click\', \'note-5\')"></div>',
    emits: ['node-click'],
  },
}))

vi.mock('@/components/LinkSuggestionInbox.vue', () => ({
  default: {
    name: 'LinkSuggestionInbox',
    template: '<div class="link-inbox-stub" @click="$emit(\'navigate\', \'note-6\')"></div>',
    emits: ['navigate'],
  },
}))

vi.mock('@/components/TagTree.vue', () => ({
  default: {
    name: 'TagTree',
    template: '<div class="tag-tree-stub"></div>',
    props: ['tags'],
    emits: ['filter'],
  },
}))

vi.mock('@/components/FeedbackModal.vue', () => ({
  default: {
    name: 'FeedbackModal',
    template: '<div class="feedback-modal-stub"></div>',
    emits: ['close', 'submitted'],
  },
}))

vi.mock('@/components/SettingsModal.vue', () => ({
  default: {
    name: 'SettingsModal',
    template: `
      <div class="settings-modal-stub">
        <button class="saved-no-vault-change-btn" @click="$emit('saved', { vaultPathChanged: false })" />
        <button class="saved-vault-change-btn" @click="$emit('saved', { vaultPathChanged: true })" />
        <button class="setup-complete-btn" @click="$emit('setup-complete')" />
      </div>
    `,
    props: ['modelValue', 'isSetup', 'beforeVaultSwitch'],
    emits: ['update:modelValue', 'saved', 'setup-complete'],
  },
}))

describe('HomeView', () => {
  let wrapper

  beforeEach(() => {
    vi.clearAllMocks()
    vi.spyOn(window, 'confirm').mockReturnValue(true)
    // Mock isDesktopApp
    vi.spyOn(apiClient, 'isDesktopApp').mockReturnValue(false)
  })

  afterEach(() => {
    if (wrapper) {
      wrapper.unmount()
    }
  })

  // ============================================================================
  // Rendering Tests
  // ============================================================================

  describe('Rendering', () => {
    it('renders the 3-column layout', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])

      wrapper = mount(HomeView)
      await flushPromises()

      expect(wrapper.find('.sidebar-left').exists()).toBe(true)
      expect(wrapper.find('.main-content').exists()).toBe(true)
      expect(wrapper.find('.sidebar-right').exists()).toBe(true)
    })

    it('renders header with logo', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])

      wrapper = mount(HomeView)
      await flushPromises()

      expect(wrapper.find('.app-header').exists()).toBe(true)
      expect(wrapper.find('.logo').text()).toBe('Grafyn')
    })

    it('renders TreeNav in left sidebar', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])

      wrapper = mount(HomeView)
      await flushPromises()

      expect(wrapper.find('.sidebar-left .tree-nav-stub').exists()).toBe(true)
    })

    it('renders the link inbox in the right sidebar', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])

      wrapper = mount(HomeView)
      await flushPromises()

      expect(wrapper.find('.sidebar-right .link-inbox-stub').exists()).toBe(true)
    })
  })

  // ============================================================================
  // Error handling
  // ============================================================================

  describe('Error handling', () => {
    it('surfaces a toast when loading notes fails, instead of failing silently', async () => {
      vi.spyOn(apiClient.notes, 'list').mockRejectedValue(new Error('vault unreadable'))

      wrapper = mount(HomeView)
      await flushPromises()

      expect(toastError).toHaveBeenCalledTimes(1)
      expect(toastError.mock.calls[0][0]).toMatch(/failed to load notes.*vault unreadable/i)
    })

    it('says why a save or a delete failed', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
      vi.spyOn(apiClient.notes, 'get').mockImplementation(async (id) => ({ id, title: id }))
      vi.spyOn(apiClient.notes, 'update').mockRejectedValue(new Error('file is locked'))
      vi.spyOn(apiClient.notes, 'delete').mockRejectedValue(new Error('access denied'))
      wrapper = mount(HomeView)
      await flushPromises()
      await wrapper.find('.full-graph-stub').trigger('click')
      await flushPromises()

      await wrapper.find('.save-btn').trigger('click')
      await flushPromises()
      expect(toastError).toHaveBeenLastCalledWith('Failed to save note: file is locked')

      wrapper.findComponent({ name: 'ConfirmDialog' }).vm.$emit('confirm')
      await flushPromises()
      expect(toastError).toHaveBeenLastCalledWith('Failed to delete note: access denied')
    })
  })

  // ============================================================================
  // Navigation & Data Loading
  // ============================================================================

  describe('Navigation', () => {
    it('loads note when TreeNav emits select', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
      const getSpy = vi.spyOn(apiClient.notes, 'get').mockResolvedValue({
        id: 'note-2',
        title: 'Selected Note',
      })

      wrapper = mount(HomeView)
      await flushPromises()

      await wrapper.find('.tree-nav-stub').trigger('click')
      await flushPromises()

      expect(getSpy).toHaveBeenCalledWith('note-2')
      expect(wrapper.find('.note-editor-stub').exists()).toBe(true)
    })

    it('loads note when SearchBar emits select', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
      const getSpy = vi.spyOn(apiClient.notes, 'get').mockResolvedValue({
        id: 'note-1',
        title: 'Search Note',
      })

      wrapper = mount(HomeView)
      await flushPromises()

      await wrapper.find('.search-bar-stub').trigger('click')
      await flushPromises()

      expect(getSpy).toHaveBeenCalledWith('note-1')
    })

    it('keeps the newest selected note when earlier requests finish later', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])

      let resolveFirst
      let resolveSecond
      vi.spyOn(apiClient.notes, 'get').mockImplementation((id) => {
        if (id === 'note-2') {
          return new Promise((resolve) => { resolveFirst = resolve })
        }
        if (id === 'note-5') {
          return new Promise((resolve) => { resolveSecond = resolve })
        }
        return Promise.resolve({ id, title: id })
      })

      wrapper = mount(HomeView)
      await flushPromises()

      await wrapper.find('.tree-nav-stub').trigger('click')
      await wrapper.find('.full-graph-stub').trigger('click')

      resolveSecond({ id: 'note-5', title: 'Newest Note' })
      await flushPromises()
      resolveFirst({ id: 'note-2', title: 'Older Note' })
      await flushPromises()

      expect(wrapper.find('.editor-panel-title').text()).toBe('Newest Note')
    })
  })

  describe('Contradictions', () => {
    it('drops a slow answer that belongs to the previous note', async () => {
      vi.useFakeTimers()
      try {
        vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
        vi.spyOn(apiClient.notes, 'get').mockImplementation(async (id) => ({ id, title: id }))
        let answerFirst
        vi.spyOn(apiClient.retrieval, 'contradictions').mockImplementation((id) =>
          id === 'note-5' ? new Promise((resolve) => { answerFirst = resolve }) : Promise.resolve([
            { note_id: 'y', title: 'Conflicts with the open note', details: 'Status differs', similarity_score: 1 }
          ])
        )
        wrapper = mount(HomeView)
        await flushPromises()

        await wrapper.find('.full-graph-stub').trigger('click')
        await vi.advanceTimersByTimeAsync(300)
        await wrapper.find('.tree-nav-stub').trigger('click')
        await vi.advanceTimersByTimeAsync(300)
        answerFirst([{ note_id: 'x', title: 'Conflicts with the first note', details: 'd', similarity_score: 1 }])
        await vi.advanceTimersByTimeAsync(0)

        expect(apiClient.retrieval.contradictions).toHaveBeenCalledTimes(2)
        expect(wrapper.text()).not.toContain('Conflicts with the first note')
        expect(wrapper.find('.contradiction-item').text()).toMatch(/Conflicts with the open note\s*Status differs/)
      } finally {
        vi.useRealTimers()
      }
    })

    it('does not ask for contradictions after the page is left', async () => {
      vi.useFakeTimers()
      try {
        vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
        vi.spyOn(apiClient.notes, 'get').mockImplementation(async (id) => ({ id, title: id }))
        const contradictions = vi.spyOn(apiClient.retrieval, 'contradictions').mockResolvedValue([])
        wrapper = mount(HomeView)
        await wrapper.find('.full-graph-stub').trigger('click')
        await vi.advanceTimersByTimeAsync(0)
        contradictions.mockClear()
        wrapper.unmount()
        wrapper = null

        await vi.advanceTimersByTimeAsync(300)

        expect(contradictions).not.toHaveBeenCalled()
      } finally {
        vi.useRealTimers()
      }
    })
  })

  describe('Window focus', () => {
    let rebuildSpy

    async function mountAndFocus() {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
      wrapper = mount(HomeView)
      await flushPromises()
      apiClient.notes.list.mockClear()
      window.dispatchEvent(new Event('focus'))
      await flushPromises()
    }

    beforeEach(() => {
      bootState.ready = true
      rebuildSpy = vi.spyOn(apiClient.graph, 'rebuild').mockResolvedValue({})
    })

    it('syncs the vault, then reloads the list', async () => {
      let finishRebuild
      rebuildSpy.mockReturnValue(new Promise((resolve) => { finishRebuild = resolve }))
      await mountAndFocus()
      expect(rebuildSpy).toHaveBeenCalledTimes(1)
      expect(apiClient.notes.list).not.toHaveBeenCalled()

      // A second focus while the first sync runs starts nothing
      window.dispatchEvent(new Event('focus'))
      expect(rebuildSpy).toHaveBeenCalledTimes(1)

      apiClient.notes.list.mockResolvedValue([{ id: 'new', title: 'Added in Obsidian' }])
      finishRebuild({})
      await flushPromises()
      expect(wrapper.findComponent({ name: 'TreeNav' }).props('notes')).toHaveLength(1)

      window.dispatchEvent(new Event('focus'))
      expect(rebuildSpy).toHaveBeenCalledTimes(2)
    })

    it('leaves the open note alone', async () => {
      vi.spyOn(apiClient.notes, 'get').mockImplementation(async (id) => ({ id, title: id }))
      await mountAndFocus()
      await wrapper.find('.full-graph-stub').trigger('click')
      await flushPromises()
      const editor = wrapper.findComponent({ name: 'NoteEditor' })
      const openNote = editor.props('note')
      editor.vm.isDirty = true
      apiClient.notes.get.mockClear()

      window.dispatchEvent(new Event('focus'))
      await flushPromises()

      expect(apiClient.notes.get).not.toHaveBeenCalled()
      expect(editor.props('note')).toBe(openNote)
      expect(editor.vm.isDirty).toBe(true)
    })

    it.each(['rebuild', 'list'])('shows no toast when %s fails, and tries again on the next focus', async (step) => {
      await mountAndFocus()
      const spy = step === 'rebuild' ? rebuildSpy : apiClient.notes.list
      spy.mockRejectedValueOnce(new Error('busy'))
      rebuildSpy.mockClear()

      window.dispatchEvent(new Event('focus'))
      await flushPromises()
      window.dispatchEvent(new Event('focus'))
      await flushPromises()

      expect(toastError).not.toHaveBeenCalled()
      expect(rebuildSpy).toHaveBeenCalledTimes(2)
    })

    it('does nothing before startup is done or after the page is left', async () => {
      bootState.ready = false
      await mountAndFocus()
      expect(rebuildSpy).not.toHaveBeenCalled()

      bootState.ready = true
      wrapper.unmount()
      wrapper = null
      window.dispatchEvent(new Event('focus'))
      expect(rebuildSpy).not.toHaveBeenCalled()
    })
  })

  // ============================================================================
  // Full Graph View (Always Visible)
  // ============================================================================

  describe('Full Graph View', () => {
    it('shows graph container by default', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])

      wrapper = mount(HomeView)
      await flushPromises()

      expect(wrapper.find('.full-graph-container').exists()).toBe(true)
      expect(wrapper.find('.full-graph-stub').exists()).toBe(true)
    })

    it('opens editor overlay when graph node is clicked', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
      vi.spyOn(apiClient.notes, 'get').mockResolvedValue({
        id: 'note-5',
        title: 'Graph Note',
      })

      wrapper = mount(HomeView)
      await flushPromises()

      await wrapper.find('.full-graph-stub').trigger('click')
      await flushPromises()

      // Editor opens as overlay, graph stays visible
      expect(wrapper.find('.editor-panel-overlay').exists()).toBe(true)
      expect(wrapper.find('.note-editor-stub').exists()).toBe(true)
      expect(wrapper.find('.full-graph-container').exists()).toBe(true)
    })

    it('saves the title emitted by NoteEditor instead of forcing the stale header title', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
      vi.spyOn(apiClient.notes, 'get')
        .mockResolvedValueOnce({
          id: 'note-5',
          title: 'Original Title',
          content: '',
          status: 'draft',
          tags: []
        })
        .mockResolvedValueOnce({
          id: 'note-5',
          title: 'Original Title',
          content: '',
          status: 'draft',
          tags: []
        })
        .mockResolvedValueOnce({
          id: 'note-5',
          title: 'Updated',
          content: '',
          status: 'draft',
          tags: []
        })
      const updateSpy = vi.spyOn(apiClient.notes, 'update').mockResolvedValue({})

      wrapper = mount(HomeView)
      await flushPromises()

      await wrapper.find('.full-graph-stub').trigger('click')
      await flushPromises()
      await wrapper.find('.save-btn').trigger('click')
      await flushPromises()

      expect(updateSpy).toHaveBeenCalledWith('note-5', expect.objectContaining({
        title: 'Updated'
      }))
    })
  })

  // ============================================================================
  // Unsaved edits
  // ============================================================================

  describe('Unsaved edits', () => {
    const editor = () => wrapper.findComponent({ name: 'NoteEditor' })
    let getSpy

    async function openDirtyNote() {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
      getSpy = vi.spyOn(apiClient.notes, 'get').mockImplementation(async (id) => ({ id, title: id }))
      wrapper = mount(HomeView)
      await flushPromises()
      await wrapper.find('.full-graph-stub').trigger('click')
      await flushPromises()
      editor().vm.isDirty = true
      getSpy.mockClear()
    }

    it.each([
      ['selecting another note', '.tree-nav-stub'],
      ['selecting a search result', '.search-bar-stub'],
      ['following a backlink', '.backlinks-panel-stub'],
      ['starting a new note', '[data-guide="new-note-btn"]'],
      ['closing the editor', '.close-btn'],
    ])('keeps the note open when the user cancels %s', async (_name, selector) => {
      await openDirtyNote()
      window.confirm.mockReturnValue(Promise.resolve(false))

      await wrapper.find(selector).trigger('click')
      await flushPromises()

      expect(getSpy).not.toHaveBeenCalled()
      expect(editor().props('note').id).toBe('note-5')
      expect(editor().vm.isDirty).toBe(true)
    })

    it('opens the other note once the user agrees to discard', async () => {
      await openDirtyNote()

      await wrapper.find('.tree-nav-stub').trigger('click')
      await flushPromises()

      expect(window.confirm).toHaveBeenCalledTimes(1)
      expect(editor().props('note').id).toBe('note-2')
      expect(editor().vm.isDirty).toBe(false)
    })

    it('does not ask when nothing was edited', async () => {
      await openDirtyNote()
      editor().vm.isDirty = false

      await wrapper.find('.tree-nav-stub').trigger('click')
      await flushPromises()

      expect(window.confirm).not.toHaveBeenCalled()
    })

    const selectedId = () => wrapper.findComponent({ name: 'TreeNav' }).props('selectedId')

    // Clicks note-2 and returns the function that finishes loading it
    async function startLoadingNextNote() {
      let resolveNext
      getSpy.mockImplementation((id) =>
        id === 'note-2'
          ? new Promise((resolve) => { resolveNext = () => resolve({ id, title: id }) })
          : Promise.resolve({ id, title: id })
      )
      await wrapper.find('.tree-nav-stub').trigger('click')
      await flushPromises()
      return async () => {
        resolveNext()
        await flushPromises()
      }
    }

    it.each([
      ['keeps', false, 'note-5'],
      ['discards', true, 'note-2'],
    ])('asks about text typed while the next note loads and %s it', async (_name, answer, openId) => {
      await openDirtyNote()
      const finishLoading = await startLoadingNextNote()
      expect(window.confirm).toHaveBeenCalledTimes(1)
      editor().vm.isDirty = true
      window.confirm.mockReturnValue(Promise.resolve(answer))

      await finishLoading()

      expect(window.confirm).toHaveBeenCalledTimes(2)
      expect(editor().props('note').id).toBe(openId)
      expect(selectedId()).toBe(openId)
      expect(editor().vm.isDirty).toBe(!answer)
    })

    it('says why a note failed to load and stays on the open one with its edits', async () => {
      await openDirtyNote()
      getSpy.mockRejectedValue(new Error('file is gone'))

      await wrapper.find('.tree-nav-stub').trigger('click')
      await flushPromises()

      expect(toastError).toHaveBeenCalledWith('Failed to load note: file is gone')
      expect(editor().props('note').id).toBe('note-5')
      expect(selectedId()).toBe('note-5')
      expect(editor().vm.isDirty).toBe(true)
    })

    async function startDeletingOpenNote() {
      let resolveDelete
      vi.spyOn(apiClient.notes, 'delete').mockReturnValue(
        new Promise((resolve) => { resolveDelete = resolve })
      )
      await wrapper.find('.delete-btn').trigger('click')
      wrapper.findComponent({ name: 'ConfirmDialog' }).vm.$emit('confirm')
      await flushPromises()
      return async () => {
        resolveDelete()
        await flushPromises()
      }
    }

    it('closes the deleted note', async () => {
      await openDirtyNote()
      const finishDelete = await startDeletingOpenNote()

      await finishDelete()

      expect(editor().exists()).toBe(false)
      expect(selectedId()).toBe(null)
      expect(window.confirm).not.toHaveBeenCalled()
    })

    it('keeps the note that was opened while another one was being deleted', async () => {
      await openDirtyNote()
      const finishDelete = await startDeletingOpenNote()
      await wrapper.find('.tree-nav-stub').trigger('click')
      await flushPromises()
      editor().vm.isDirty = true

      await finishDelete()

      expect(editor().props('note').id).toBe('note-2')
      expect(selectedId()).toBe('note-2')
      expect(editor().vm.isDirty).toBe(true)
      expect(toastSuccess).toHaveBeenCalledWith('Note deleted')
    })

    it('still opens the note that was loading when the delete finished', async () => {
      await openDirtyNote()
      const finishDelete = await startDeletingOpenNote()
      const finishLoading = await startLoadingNextNote()

      await finishDelete()
      expect(editor().exists()).toBe(false)
      expect(selectedId()).toBe('note-2')
      await finishLoading()

      expect(editor().props('note').id).toBe('note-2')
    })

    it('opens the note that was loading when a draft finished saving', async () => {
      await openDirtyNote()
      await wrapper.find('[data-guide="new-note-btn"]').trigger('click')
      await flushPromises()
      let resolveCreate
      vi.spyOn(apiClient.notes, 'create').mockReturnValue(
        new Promise((resolve) => { resolveCreate = resolve })
      )
      await wrapper.find('.save-btn').trigger('click')
      const finishLoading = await startLoadingNextNote()

      resolveCreate({ id: 'created', title: 'Created' })
      await flushPromises()
      await finishLoading()

      expect(editor().props('note').id).toBe('note-2')
      expect(selectedId()).toBe('note-2')
    })

    it('asks before text typed while a distilled note reloads overwrites it', async () => {
      await openDirtyNote()
      editor().vm.isDirty = false
      let resolveList
      apiClient.notes.list.mockReturnValue(new Promise((resolve) => { resolveList = resolve }))
      editor().vm.$emit('distill-success', {})
      await flushPromises()
      getSpy.mockImplementation(async (id) => ({ id, title: id, content: 'With extracted links' }))
      editor().vm.isDirty = true
      resolveList([])
      await flushPromises()
      window.confirm.mockReturnValue(Promise.resolve(false))
      const updateSpy = vi.spyOn(apiClient.notes, 'update').mockResolvedValue({})

      await wrapper.find('.save-btn').trigger('click')
      await flushPromises()

      expect(window.confirm).toHaveBeenCalledTimes(1)
      expect(updateSpy).not.toHaveBeenCalled()
    })

    it('leaves a note with edits as it was opened when the save of the previous note ends', async () => {
      await openDirtyNote()
      let resolveUpdate
      vi.spyOn(apiClient.notes, 'update').mockReturnValue(
        new Promise((resolve) => { resolveUpdate = resolve })
      )
      await wrapper.find('.save-btn').trigger('click')
      await flushPromises()
      await wrapper.find('.tree-nav-stub').trigger('click')
      await flushPromises()
      editor().vm.isDirty = true
      getSpy.mockImplementation(async (id) => ({ id, title: id, content: 'Newer on disk' }))

      resolveUpdate({})
      await flushPromises()

      // The version it was opened from is what the next save compares with the disk
      expect(editor().props('note')).toEqual({ id: 'note-2', title: 'note-2' })
      expect(editor().vm.isDirty).toBe(true)
    })

    it('keeps edits when the same note reloads after a save', async () => {
      await openDirtyNote()
      vi.spyOn(apiClient.notes, 'update').mockResolvedValue({})

      await wrapper.find('.save-btn').trigger('click')
      await flushPromises()

      expect(getSpy).toHaveBeenCalledWith('note-5')
      expect(editor().vm.isDirty).toBe(true)
    })

    it.each([
      ['title', { title: 'Renamed elsewhere' }],
      ['content', { content: 'Text from another program' }],
      ['status', { status: 'canonical' }],
      ['tags', { tags: ['a', 'b'] }],
    ])('asks before it overwrites a %s that changed on disk', async (_field, change) => {
      const opened = { id: 'note-5', title: 'T', content: 'C', status: 'draft', tags: ['a'] }
      await openDirtyNote()
      getSpy.mockResolvedValue(opened)
      editor().vm.isDirty = false
      wrapper.findComponent({ name: 'NoteEditor' }).vm.$emit('distill-success', {})
      await flushPromises()
      editor().vm.isDirty = true
      getSpy.mockResolvedValue({ ...opened, ...change })
      const updateSpy = vi.spyOn(apiClient.notes, 'update').mockResolvedValue({})

      window.confirm.mockReturnValue(Promise.resolve(false))
      await wrapper.find('.save-btn').trigger('click')
      await flushPromises()
      expect(window.confirm).toHaveBeenCalledTimes(1)
      expect(updateSpy).not.toHaveBeenCalled()
      expect(editor().vm.isDirty).toBe(true)
      expect(editor().props('saving')).toBe(false)
      expect(editor().props('note')).toEqual(opened)
      expect(toastSuccess).not.toHaveBeenCalled()

      window.confirm.mockReturnValue(Promise.resolve(true))
      await wrapper.find('.save-btn').trigger('click')
      await flushPromises()
      expect(updateSpy).toHaveBeenCalledTimes(1)
    })

    it('asks before text typed during a distill overwrites the distilled note', async () => {
      await openDirtyNote()
      getSpy.mockImplementation(async (id) => ({ id, title: id, content: 'With extracted links' }))
      editor().vm.$emit('distill-success', {})
      await flushPromises()
      window.confirm.mockReturnValue(Promise.resolve(false))
      const updateSpy = vi.spyOn(apiClient.notes, 'update').mockResolvedValue({})

      await wrapper.find('.save-btn').trigger('click')
      await flushPromises()

      expect(window.confirm).toHaveBeenCalledTimes(1)
      expect(updateSpy).not.toHaveBeenCalled()
    })

    it('saves without asking when only other fields changed on disk', async () => {
      await openDirtyNote()
      getSpy.mockResolvedValue({ id: 'note-5', title: 'note-5', updated_at: '2026-01-01T00:00:00Z' })
      const updateSpy = vi.spyOn(apiClient.notes, 'update').mockResolvedValue({})

      await wrapper.find('.save-btn').trigger('click')
      await flushPromises()

      expect(window.confirm).not.toHaveBeenCalled()
      expect(updateSpy).toHaveBeenCalledTimes(1)
    })

    it('lets Settings ask before a vault switch drops the edits', async () => {
      await openDirtyNote()
      const { beforeVaultSwitch } = wrapper.findComponent({ name: 'SettingsModal' }).props()

      window.confirm.mockReturnValue(Promise.resolve(false))
      expect(await beforeVaultSwitch()).toBe(false)
      expect(editor().vm.isDirty).toBe(true)
      window.confirm.mockReturnValue(Promise.resolve(true))
      expect(await beforeVaultSwitch()).toBe(true)
      // The switch can still fail, and then the note stays open
      expect(editor().vm.isDirty).toBe(true)
    })

    it('keeps the note out of reach while Settings is open', async () => {
      await openDirtyNote()

      await wrapper.find('[data-guide="settings-btn"]').trigger('click')

      expect(wrapper.find('.app-container').attributes('inert')).toBe('true')
    })

    it('marks the editor as saving until the save ends, also when it fails', async () => {
      await openDirtyNote()
      let rejectUpdate
      vi.spyOn(apiClient.notes, 'update').mockReturnValue(
        new Promise((_resolve, reject) => { rejectUpdate = reject })
      )

      await wrapper.find('.save-btn').trigger('click')
      expect(editor().props('saving')).toBe(true)
      await flushPromises()
      rejectUpdate(new Error('locked'))
      await flushPromises()

      expect(editor().props('saving')).toBe(false)
      expect(editor().vm.isDirty).toBe(true)
    })

    it('does not jump back to a saved draft after the user opened another note', async () => {
      await openDirtyNote()
      await wrapper.find('[data-guide="new-note-btn"]').trigger('click')
      await flushPromises()
      let resolveCreate
      vi.spyOn(apiClient.notes, 'create').mockReturnValue(
        new Promise((resolve) => { resolveCreate = resolve })
      )

      await wrapper.find('.save-btn').trigger('click')
      await wrapper.find('.tree-nav-stub').trigger('click')
      await flushPromises()
      resolveCreate({ id: 'created', title: 'Created' })
      await flushPromises()

      expect(editor().props('note').id).toBe('note-2')
    })

    it('keeps a new draft open when the previous draft finishes saving', async () => {
      await openDirtyNote()
      await wrapper.find('[data-guide="new-note-btn"]').trigger('click')
      await flushPromises()
      let resolveCreate
      vi.spyOn(apiClient.notes, 'create').mockReturnValue(
        new Promise((resolve) => { resolveCreate = resolve })
      )

      await wrapper.find('.save-btn').trigger('click')
      await wrapper.find('[data-guide="new-note-btn"]').trigger('click')
      await flushPromises()
      resolveCreate({ id: 'created', title: 'Created' })
      await flushPromises()

      expect(editor().exists()).toBe(true)
      expect(editor().props('note').id).toBe('')
    })

    it('stays on the notes page when the user cancels leaving it', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
      const router = createRouter({
        history: createMemoryHistory(),
        routes: [
          { path: '/', component: HomeView },
          { path: '/canvas', component: { template: '<div />' } },
        ],
      })
      await router.push('/')
      wrapper = mount(RouterView, { global: { plugins: [router] } })
      await flushPromises()
      await wrapper.find('[data-guide="new-note-btn"]').trigger('click')
      await flushPromises()
      editor().vm.isDirty = true
      window.confirm.mockReturnValue(Promise.resolve(false))

      await router.push('/canvas')
      expect(router.currentRoute.value.path).toBe('/')

      window.confirm.mockReturnValue(Promise.resolve(true))
      await router.push('/canvas')
      expect(router.currentRoute.value.path).toBe('/canvas')
    })

    it('keeps the window open when the user cancels closing it', async () => {
      apiClient.isDesktopApp.mockReturnValue(true)
      vi.spyOn(apiClient.settings, 'getStatus').mockResolvedValue({ needs_setup: false })
      const unlisten = vi.fn()
      onCloseRequested.mockResolvedValue(unlisten)
      await openDirtyNote()
      const [onClose] = onCloseRequested.mock.calls[0]

      window.confirm.mockReturnValue(Promise.resolve(false))
      const cancelled = { preventDefault: vi.fn() }
      await onClose(cancelled)
      expect(cancelled.preventDefault).toHaveBeenCalled()

      window.confirm.mockReturnValue(Promise.resolve(true))
      const accepted = { preventDefault: vi.fn() }
      await onClose(accepted)
      expect(accepted.preventDefault).not.toHaveBeenCalled()

      wrapper.unmount()
      wrapper = null
      await flushPromises()
      expect(unlisten).toHaveBeenCalled()
    })
  })

  // ============================================================================
  // Editor events
  // ============================================================================

  describe('Editor events', () => {
    async function openNote(list) {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue(list)
      vi.spyOn(apiClient.notes, 'get').mockImplementation(async (id) => ({ id, title: id }))
      wrapper = mount(HomeView)
      await flushPromises()
      await wrapper.find('.full-graph-stub').trigger('click')
      await flushPromises()
      return wrapper.findComponent({ name: 'NoteEditor' })
    }

    it('reloads the note and the list after a distill', async () => {
      const editor = await openNote([])
      apiClient.notes.list.mockClear()
      apiClient.notes.get.mockClear()

      editor.vm.$emit('distill-success', {})
      await flushPromises()

      expect(apiClient.notes.list).toHaveBeenCalledTimes(1)
      expect(apiClient.notes.get).toHaveBeenCalledWith('note-5')
    })

    it.each([
      ['title', 'target note', 'a'],
      ['title over another note with that alias', 'Shared', 'b'],
      ['alias', 'Nickname', 'a'],
      ['path without extension', 'folder/target', 'a'],
      ['title before a heading', 'Target Note#Intro', 'a'],
      ['title that contains #', 'C# notes', 'c'],
    ])('opens the linked note by %s', async (_name, target, id) => {
      const editor = await openNote([
        { id: 'a', title: 'Target Note', aliases: ['Nickname', 'Shared'], relative_path: 'folder/Target.md' },
        { id: 'b', title: 'Shared', aliases: [], relative_path: 'shared.md' },
        { id: 'c', title: 'C# notes', aliases: [], relative_path: 'c-notes.md' },
        { id: 'd', title: 'C', aliases: [], relative_path: 'c.md' },
      ])

      editor.vm.$emit('navigate', target)
      await flushPromises()

      expect(apiClient.notes.get).toHaveBeenLastCalledWith(id)
      expect(toastError).not.toHaveBeenCalled()
    })

    it.each([
      ['the lowest id among equal titles', 'Meeting', 'a'],
      ['the lowest id among equal aliases', 'Standup', 'a'],
      ['a path before a title', 'work/plan.md', 'c'],
      ['a title before a path without extension', 'Plan', 'e'],
    ])('resolves a link like the graph index: %s', async (_name, target, id) => {
      // The list arrives newest first, not in id order
      const editor = await openNote([
        { id: 'd', title: 'work/plan.md', aliases: [], relative_path: 'plan.md' },
        { id: 'c', title: 'Other', aliases: [], relative_path: 'work/plan.md' },
        { id: 'b', title: 'Meeting', aliases: ['Standup'], relative_path: 'b.md' },
        { id: 'a', title: 'Meeting', aliases: ['Standup'], relative_path: 'a.md' },
        { id: 'e', title: 'Plan', aliases: [], relative_path: 'e.md' },
      ])

      editor.vm.$emit('navigate', target)
      await flushPromises()

      expect(apiClient.notes.get).toHaveBeenLastCalledWith(id)
    })

    it('says so when the linked note does not exist', async () => {
      const editor = await openNote([])

      editor.vm.$emit('navigate', 'Missing')
      await flushPromises()

      expect(toastError).toHaveBeenCalledWith('No note named "Missing"')
      expect(editor.props('note').id).toBe('note-5')
    })
  })

  // ============================================================================
  // Vault Switch Reset
  // ============================================================================

  describe('Tag filter', () => {
    it('counts every use of a tag and forgets the filter when the vault changes', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([
        { id: '1', title: 'A', tags: ['x'] },
        { id: '2', title: 'B', tags: ['x'] },
        { id: '3', title: 'C', tags: [] },
      ])
      wrapper = mount(HomeView)
      await flushPromises()

      const tagTree = wrapper.findComponent({ name: 'TagTree' })
      expect(tagTree.props('tags')).toEqual(['x', 'x'])

      tagTree.vm.$emit('filter', ['x'])
      await flushPromises()
      const treeNav = wrapper.findComponent({ name: 'TreeNav' })
      expect(treeNav.props('notes')).toHaveLength(2)

      await wrapper.find('.saved-vault-change-btn').trigger('click')
      await flushPromises()

      expect(treeNav.props('notes')).toHaveLength(3)
      // A new TagTree, so its own highlighted tags are gone too
      expect(wrapper.findComponent({ name: 'TagTree' }).vm).not.toBe(tagTree.vm)
    })
  })

  describe('Vault switch reset', () => {
    it('clears the selected note when settings save changes the vault path', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
      vi.spyOn(apiClient.notes, 'get').mockResolvedValue({
        id: 'note-5',
        title: 'Graph Note',
      })

      wrapper = mount(HomeView)
      await flushPromises()

      // Select a note from the old vault
      await wrapper.find('.full-graph-stub').trigger('click')
      await flushPromises()
      expect(wrapper.find('.note-editor-stub').exists()).toBe(true)

      const listSpy = vi.spyOn(apiClient.notes, 'list')
      listSpy.mockClear()

      await wrapper.find('[data-guide="settings-btn"]').trigger('click')
      await wrapper.find('.saved-vault-change-btn').trigger('click')
      await flushPromises()

      // Stale note selection from the old vault must not survive the switch
      expect(wrapper.find('.note-editor-stub').exists()).toBe(false)
      expect(listSpy).toHaveBeenCalled()
    })

    it('does not reset note selection when settings are saved without a vault path change', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
      vi.spyOn(apiClient.notes, 'get').mockResolvedValue({
        id: 'note-5',
        title: 'Graph Note',
      })

      wrapper = mount(HomeView)
      await flushPromises()

      await wrapper.find('.full-graph-stub').trigger('click')
      await flushPromises()
      expect(wrapper.find('.note-editor-stub').exists()).toBe(true)

      await wrapper.find('[data-guide="settings-btn"]').trigger('click')
      await wrapper.find('.saved-no-vault-change-btn').trigger('click')
      await flushPromises()

      expect(wrapper.find('.note-editor-stub').exists()).toBe(true)
    })

    it('clears the selected note when first-run setup completes', async () => {
      vi.spyOn(apiClient.notes, 'list').mockResolvedValue([])
      vi.spyOn(apiClient.notes, 'get').mockResolvedValue({
        id: 'note-5',
        title: 'Graph Note',
      })

      wrapper = mount(HomeView)
      await flushPromises()

      await wrapper.find('.full-graph-stub').trigger('click')
      await flushPromises()
      expect(wrapper.find('.note-editor-stub').exists()).toBe(true)

      const listSpy = vi.spyOn(apiClient.notes, 'list')
      listSpy.mockClear()

      await wrapper.find('.setup-complete-btn').trigger('click')
      await flushPromises()

      expect(wrapper.find('.note-editor-stub').exists()).toBe(false)
      expect(listSpy).toHaveBeenCalled()
    })
  })
})
