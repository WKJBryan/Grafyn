/**
 * Unit tests for NoteEditor component
 *
 * Tests cover:
 * - Component rendering with note props
 * - Edit/Preview mode switching
 * - Dirty state tracking
 * - Markdown rendering
 * - Wikilink rendering [[Note Title]] and [[Title|Display]]
 * - Save validation (title required)
 * - Delete confirmation
 * - Tag parsing (comma-separated)
 * - Status selection
 * - Event emissions
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount } from '@vue/test-utils'
import NoteEditor from '@/components/NoteEditor.vue'

const mockNotesApi = vi.hoisted(() => ({
  distill: vi.fn(),
  versions: vi.fn(async () => []),
}))

const mockToast = vi.hoisted(() => ({
  toasts: { value: [] },
  success: vi.fn(),
  error: vi.fn(),
  warning: vi.fn(),
  info: vi.fn(),
  remove: vi.fn(),
}))

vi.mock('@/composables/useToast', () => ({
  useToast: () => mockToast,
}))

vi.mock('@/api/client', () => ({
  notes: mockNotesApi,
}))

describe('NoteEditor', () => {
  let wrapper
  let mockNote

  beforeEach(() => {
    mockNote = {
      id: 'test-note-1',
      title: 'Test Note',
      content: 'Test content',
      status: 'draft',
      tags: ['test', 'sample'],
    }
  })

  afterEach(() => {
    if (wrapper) {
      wrapper.unmount()
    }
    vi.clearAllMocks()
  })

  // ============================================================================
  // Rendering Tests
  // ============================================================================

  describe('Rendering', () => {
    it('renders the component with note data', () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      expect(wrapper.find('.note-editor').exists()).toBe(true)
      expect(wrapper.find('.title-input').element.value).toBe('Test Note')
      expect(wrapper.find('.editor-textarea').element.value).toBe('Test content')
    })

    it('renders title input field', () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const titleInput = wrapper.find('.title-input')
      expect(titleInput.exists()).toBe(true)
      expect(titleInput.attributes('placeholder')).toBe('Note title...')
    })

    it('renders save and delete buttons', () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      expect(wrapper.text()).toContain('Save')
      expect(wrapper.text()).toContain('Delete')
    })

    it('does not render delete button for new note without ID', () => {
      const newNote = { ...mockNote, id: null }
      wrapper = mount(NoteEditor, {
        props: { note: newNote },
      })

      const deleteButtons = wrapper.findAll('button').filter((btn) =>
        btn.text().includes('Delete')
      )
      expect(deleteButtons).toHaveLength(0)
    })

    it('renders status select with options', () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const statusSelect = wrapper.find('.status-select')
      expect(statusSelect.exists()).toBe(true)

      const options = statusSelect.findAll('option')
      expect(options).toHaveLength(3)
      expect(options[0].text()).toBe('Draft')
      expect(options[1].text()).toBe('Canonical')
      expect(options[2].text()).toBe('Evidence')
    })

    it('renders tags input with comma-separated tags', () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const tagsInput = wrapper.find('.tags-input')
      expect(tagsInput.element.value).toBe('test, sample')
    })

    it('renders empty tags input when note has no tags', () => {
      const noteWithoutTags = { ...mockNote, tags: [] }
      wrapper = mount(NoteEditor, {
        props: { note: noteWithoutTags },
      })

      const tagsInput = wrapper.find('.tags-input')
      expect(tagsInput.element.value).toBe('')
    })
  })

  // ============================================================================
  // Mode Switching Tests
  // ============================================================================

  describe('Mode Switching', () => {
    it('starts in edit mode by default', () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const editTab = wrapper.findAll('.tab-btn')[0]
      expect(editTab.classes()).toContain('active')
      expect(wrapper.find('.editor-textarea').exists()).toBe(true)
    })

    it('switches to preview mode when preview tab is clicked', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const previewTab = wrapper.findAll('.tab-btn')[1]
      await previewTab.trigger('click')

      expect(previewTab.classes()).toContain('active')
      expect(wrapper.find('.editor-preview').exists()).toBe(true)
      expect(wrapper.find('.editor-textarea').exists()).toBe(false)
    })

    it('switches back to edit mode when edit tab is clicked', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      // Switch to preview
      const previewTab = wrapper.findAll('.tab-btn')[1]
      await previewTab.trigger('click')

      // Switch back to edit
      const editTab = wrapper.findAll('.tab-btn')[0]
      await editTab.trigger('click')

      expect(editTab.classes()).toContain('active')
      expect(wrapper.find('.editor-textarea').exists()).toBe(true)
    })

    it('shows correct tab as active', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const tabs = wrapper.findAll('.tab-btn')
      const editTab = tabs[0]
      const previewTab = tabs[1]

      // Initially edit is active
      expect(editTab.classes()).toContain('active')
      expect(previewTab.classes()).not.toContain('active')

      // Click preview
      await previewTab.trigger('click')

      expect(editTab.classes()).not.toContain('active')
      expect(previewTab.classes()).toContain('active')
    })
  })

  // ============================================================================
  // Dirty State Tests
  // ============================================================================

  describe('Dirty State Tracking', () => {
    it('save button is disabled when not dirty', () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      expect(saveButton.attributes('disabled')).toBeDefined()
    })

    it('save button is enabled after title change', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const titleInput = wrapper.find('.title-input')
      await titleInput.setValue('New Title')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      expect(saveButton.attributes('disabled')).toBeUndefined()
    })

    it('save button is enabled after content change', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const textarea = wrapper.find('.editor-textarea')
      await textarea.setValue('New content')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      expect(saveButton.attributes('disabled')).toBeUndefined()
    })

    it('save button is enabled after status change', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const statusSelect = wrapper.find('.status-select')
      await statusSelect.setValue('canonical')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      expect(saveButton.attributes('disabled')).toBeUndefined()
    })

    it('save button is enabled after tags change', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const tagsInput = wrapper.find('.tags-input')
      await tagsInput.setValue('new, tags')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      expect(saveButton.attributes('disabled')).toBeUndefined()
    })

    it('resets dirty state when the saved note reloads', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      await wrapper.find('.title-input').setValue('Changed')
      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      await saveButton.trigger('click')

      await wrapper.setProps({
        note: { ...mockNote, title: 'Changed (from disk)' },
      })

      expect(saveButton.attributes('disabled')).toBeDefined()
      expect(wrapper.find('.title-input').element.value).toBe('Changed (from disk)')
    })

    it('lets the parent discard edits before it shows another note', async () => {
      wrapper = mount({
        components: { NoteEditor },
        props: ['note'],
        template: '<NoteEditor ref="editor" :note="note" />',
      }, { props: { note: mockNote } })
      await wrapper.find('.editor-textarea').setValue('Unsaved')
      expect(wrapper.vm.$refs.editor.isDirty).toBe(true)

      wrapper.vm.$refs.editor.isDirty = false
      await wrapper.setProps({ note: { ...mockNote, id: 'other', content: 'Other text' } })

      expect(wrapper.find('.editor-textarea').element.value).toBe('Other text')
    })

    it('keeps text typed while the save was running', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const textarea = wrapper.find('.editor-textarea')
      await textarea.setValue('Saved text')
      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      await saveButton.trigger('click')
      await textarea.setValue('Saved text plus more')

      await wrapper.setProps({ note: { ...mockNote, content: 'Saved text' } })

      expect(textarea.element.value).toBe('Saved text plus more')
      expect(saveButton.attributes('disabled')).toBeUndefined()
    })
  })

  // ============================================================================
  // Markdown Rendering Tests
  // ============================================================================

  describe('Markdown Rendering', () => {
    it('renders markdown in preview mode', async () => {
      const noteWithMarkdown = {
        ...mockNote,
        content: '# Heading\n\n**Bold text**\n\n- List item',
      }

      wrapper = mount(NoteEditor, {
        props: { note: noteWithMarkdown },
      })

      // Switch to preview
      await wrapper.findAll('.tab-btn')[1].trigger('click')

      const preview = wrapper.find('.editor-preview')
      const html = preview.html()

      expect(html).toContain('<h1')
      expect(html).toContain('Heading')
      expect(html).toContain('<strong>')
      expect(html).toContain('Bold text')
      expect(html).toContain('<li>')
    })

    it('gives headings the ids that links inside the note point to', async () => {
      wrapper = mount(NoteEditor, {
        props: {
          note: {
            ...mockNote,
            content: '[Go](#getting-started)\n\n## Getting *Started*\n\n## Bad <img src=x onerror=alert(1)>',
          },
        },
      })

      await wrapper.findAll('.tab-btn')[1].trigger('click')

      const preview = wrapper.find('.editor-preview')
      expect(preview.find('a').attributes('href')).toBe('#getting-started')
      expect(preview.find('h2#getting-started').html()).toContain('Getting <em>Started</em>')
      expect(preview.find('img').attributes('onerror')).toBeUndefined()
    })

    it('renders code blocks in preview', async () => {
      const noteWithCode = {
        ...mockNote,
        content: '```javascript\nconst x = 5;\n```',
      }

      wrapper = mount(NoteEditor, {
        props: { note: noteWithCode },
      })

      await wrapper.findAll('.tab-btn')[1].trigger('click')

      const preview = wrapper.find('.editor-preview')
      const html = preview.html()

      expect(html).toContain('code')
      expect(html).toContain('const x = 5;')
    })

    it('handles empty content in preview', async () => {
      const emptyNote = { ...mockNote, content: '' }

      wrapper = mount(NoteEditor, {
        props: { note: emptyNote },
      })

      await wrapper.findAll('.tab-btn')[1].trigger('click')

      const preview = wrapper.find('.editor-preview')
      expect(preview.html()).toBeTruthy()
    })
  })

  // ============================================================================
  // Wikilink Rendering Tests
  // ============================================================================

  describe('Wikilink Rendering', () => {
    it('renders simple wikilinks [[Note Title]]', async () => {
      const noteWithWikilink = {
        ...mockNote,
        content: 'This links to [[Target Note]]',
      }

      wrapper = mount(NoteEditor, {
        props: { note: noteWithWikilink },
      })

      await wrapper.findAll('.tab-btn')[1].trigger('click')

      const preview = wrapper.find('.editor-preview')
      const html = preview.html()

      expect(html).toContain('class="wikilink"')
      expect(html).toContain('data-target="Target Note"')
      expect(html).toContain('Target Note')
    })

    it('renders wikilinks with display text [[Target|Display]]', async () => {
      const noteWithWikilink = {
        ...mockNote,
        content: 'This links to [[Actual Target|Display Text]]',
      }

      wrapper = mount(NoteEditor, {
        props: { note: noteWithWikilink },
      })

      await wrapper.findAll('.tab-btn')[1].trigger('click')

      const preview = wrapper.find('.editor-preview')
      const html = preview.html()

      expect(html).toContain('class="wikilink"')
      expect(html).toContain('data-target="Actual Target"')
      expect(html).toContain('Display Text')
      // The wikilink span shows "Display Text" not "Actual Target" as visible text
      expect(html).toContain('>Display Text</span>')
    })

    it('renders multiple wikilinks', async () => {
      const noteWithMultipleLinks = {
        ...mockNote,
        content: 'Links to [[Note A]], [[Note B]], and [[Note C|C]]',
      }

      wrapper = mount(NoteEditor, {
        props: { note: noteWithMultipleLinks },
      })

      await wrapper.findAll('.tab-btn')[1].trigger('click')

      const preview = wrapper.find('.editor-preview')
      const html = preview.html()

      expect(html).toContain('data-target="Note A"')
      expect(html).toContain('data-target="Note B"')
      expect(html).toContain('data-target="Note C"')
    })

    it('emits navigate with the link target when a wikilink or embed is clicked', async () => {
      wrapper = mount(NoteEditor, {
        props: {
          note: {
            ...mockNote,
            content: `See [[R & D "plan"|the plan]], [[Bob's note]], [[C# notes]] and ![[Embedded]]`,
          },
        },
      })

      await wrapper.findAll('.tab-btn')[1].trigger('click')
      const links = wrapper.findAll('.wikilink')
      await links[0].trigger('click')
      await links[1].trigger('click')
      await links[2].trigger('click')
      await wrapper.find('.embed-title').trigger('click')
      await wrapper.find('.editor-preview').trigger('click')

      expect(wrapper.emitted('navigate')).toEqual([
        ['R & D "plan"'],
        ["Bob's note"],
        ['C# notes'],
        ['Embedded'],
      ])
    })

    it('does not let markup in a wikilink through', async () => {
      wrapper = mount(NoteEditor, {
        props: {
          note: {
            ...mockNote,
            content: '[[x" onclick="alert(1)]] <a title="[[y onmouseover=alert(1) z]]">t</a> [[<img src=q onerror=alert(1)>]] [x](http://e.com "[[a|<img src=x onerror=alert(1)>]]")',
          },
        },
      })

      await wrapper.findAll('.tab-btn')[1].trigger('click')

      for (const el of wrapper.find('.editor-preview').element.querySelectorAll('*')) {
        expect(el.getAttributeNames().filter((name) => name.startsWith('on'))).toEqual([])
      }
    })
  })

  // ============================================================================
  // Save Functionality Tests
  // ============================================================================

  describe('Save Functionality', () => {
    it('emits save event with note data when save is clicked', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      // Make changes
      await wrapper.find('.title-input').setValue('Updated Title')
      await wrapper.find('.editor-textarea').setValue('Updated content')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      await saveButton.trigger('click')

      expect(wrapper.emitted('save')).toBeTruthy()
      expect(wrapper.emitted('save')[0]).toEqual([
        'test-note-1',
        {
          title: 'Updated Title',
          content: 'Updated content',
          status: 'draft',
          tags: ['test', 'sample'],
        },
      ])
    })

    it('does not save when title is empty', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      // Clear title
      await wrapper.find('.title-input').setValue('')
      await wrapper.find('.editor-textarea').setValue('Some content')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      await saveButton.trigger('click')

      expect(mockToast.warning).toHaveBeenCalledWith('Please enter a title')
      expect(wrapper.emitted('save')).toBeFalsy()
    })

    it('does not save when title is only whitespace', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      await wrapper.find('.title-input').setValue('   ')
      await wrapper.find('.editor-textarea').setValue('Content')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      await saveButton.trigger('click')

      expect(mockToast.warning).toHaveBeenCalled()
      expect(wrapper.emitted('save')).toBeFalsy()
    })

    it('stays dirty after clicking save, so a failed save can be retried', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      await wrapper.find('.title-input').setValue('Updated')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      await saveButton.trigger('click')

      expect(saveButton.attributes('disabled')).toBeUndefined()
    })

    it('disables save while a save is running', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote, saving: true },
      })

      await wrapper.find('.title-input').setValue('Updated')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      expect(saveButton.attributes('disabled')).toBeDefined()
    })

    it('distills the open note', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: { ...mockNote, status: 'evidence' } },
      })
      mockNotesApi.distill.mockResolvedValue({ created_note_ids: ['a1'] })

      await wrapper.find('[data-guide="distill-btn"]').trigger('click')
      expect(mockNotesApi.distill.mock.calls).toEqual([[mockNote.id]])
    })

    it('disables distill while there are unsaved edits', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: { ...mockNote, status: 'evidence' } },
      })

      const distillButton = wrapper.find('[data-guide="distill-btn"]')
      expect(distillButton.attributes('disabled')).toBeUndefined()
      await wrapper.find('.editor-textarea').setValue('Unsaved')
      expect(distillButton.attributes('disabled')).toBeDefined()
    })
  })

  // ============================================================================
  // Delete Functionality Tests
  // ============================================================================

  describe('Delete Functionality', () => {
    it('emits delete event with note ID when delete is clicked', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const deleteButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Delete')
      )
      await deleteButton.trigger('click')

      expect(wrapper.emitted('delete')).toBeTruthy()
      expect(wrapper.emitted('delete')[0]).toEqual(['test-note-1'])
    })
  })

  // ============================================================================
  // Tag Parsing Tests
  // ============================================================================

  describe('Tag Parsing', () => {
    it('parses comma-separated tags correctly', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: { ...mockNote, tags: [] } },
      })

      const tagsInput = wrapper.find('.tags-input')
      await tagsInput.setValue('tag1, tag2, tag3')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      await saveButton.trigger('click')

      expect(wrapper.emitted('save')[0][1].tags).toEqual(['tag1', 'tag2', 'tag3'])
    })

    it('trims whitespace from tags', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: { ...mockNote, tags: [] } },
      })

      await wrapper.find('.tags-input').setValue('  tag1  ,  tag2  ,  tag3  ')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      await saveButton.trigger('click')

      expect(wrapper.emitted('save')[0][1].tags).toEqual(['tag1', 'tag2', 'tag3'])
    })

    it('filters out empty tags', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: { ...mockNote, tags: [] } },
      })

      await wrapper.find('.tags-input').setValue('tag1, , tag2, ,tag3')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      await saveButton.trigger('click')

      expect(wrapper.emitted('save')[0][1].tags).toEqual(['tag1', 'tag2', 'tag3'])
    })

    it('handles empty tags input', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      await wrapper.find('.tags-input').setValue('')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      await saveButton.trigger('click')

      expect(wrapper.emitted('save')[0][1].tags).toEqual([])
    })
  })

  // ============================================================================
  // Status Selection Tests
  // ============================================================================

  describe('Status Selection', () => {
    it('updates status when changed', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const statusSelect = wrapper.find('.status-select')
      await statusSelect.setValue('canonical')

      const saveButton = wrapper.findAll('button').find((btn) =>
        btn.text().includes('Save')
      )
      await saveButton.trigger('click')

      expect(wrapper.emitted('save')[0][1].status).toBe('canonical')
    })

    it('shows current status as selected', () => {
      wrapper = mount(NoteEditor, {
        props: { note: { ...mockNote, status: 'canonical' } },
      })

      const statusSelect = wrapper.find('.status-select')
      expect(statusSelect.element.value).toBe('canonical')
    })
  })

  // ============================================================================
  // Props Update Tests
  // ============================================================================

  describe('Props Updates', () => {
    it('updates local state when note prop changes', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      const newNote = {
        ...mockNote,
        title: 'New Title from Props',
        content: 'New content from props',
      }

      await wrapper.setProps({ note: newNote })

      expect(wrapper.find('.title-input').element.value).toBe('New Title from Props')
      expect(wrapper.find('.editor-textarea').element.value).toBe(
        'New content from props'
      )
    })

    it('updates tags input when note tags change', async () => {
      wrapper = mount(NoteEditor, {
        props: { note: mockNote },
      })

      await wrapper.setProps({
        note: { ...mockNote, tags: ['new', 'tags'] },
      })

      expect(wrapper.find('.tags-input').element.value).toBe('new, tags')
    })
  })
})
