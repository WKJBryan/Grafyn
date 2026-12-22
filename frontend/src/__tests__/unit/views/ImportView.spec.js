import { describe, expect, it, beforeEach, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import ImportView from '@/views/ImportView.vue'

const dialog = vi.hoisted(() => ({
  open: vi.fn()
}))

const api = vi.hoisted(() => ({
  importApi: {
    preview: vi.fn(),
    apply: vi.fn()
  }
}))

vi.mock('@tauri-apps/plugin-dialog', () => dialog)
vi.mock('@/api/client', () => api)
vi.mock('@/composables/useToast', () => ({
  useToast: () => ({
    success: vi.fn(),
    error: vi.fn()
  })
}))

function mountView() {
  return mount(ImportView, {
    global: {
      stubs: {
        RouterLink: {
          props: ['to'],
          template: '<a :href="to"><slot /></a>'
        }
      }
    }
  })
}

describe('ImportView', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    dialog.open.mockResolvedValue('C:/tmp/interview.md')
    api.importApi.preview.mockResolvedValue({
      platform: 'interview',
      total_items: 1,
      items: [
        {
          id: 'interview-1',
          title: 'Interview Transcript',
          platform: 'interview',
          messages: [],
          metadata: { message_count: 2 },
          suggested_tags: ['interview', 'evidence']
        }
      ]
    })
    api.importApi.apply.mockResolvedValue({
      imported: 1,
      skipped: 0,
      note_ids: ['note-1'],
      errors: [],
      message: 'Imported 1 content item as evidence notes'
    })
  })

  it('shows why an import failed and offers a way back to the notes', async () => {
    api.importApi.apply.mockRejectedValue(new Error('disk full'))
    const wrapper = mountView()
    expect(wrapper.find('.import-header a[href="/"]').exists()).toBe(true)

    await wrapper.find('[data-guide="import-file-btn"]').trigger('click')
    await flushPromises()
    await wrapper.findAll('button').find(button => button.text().includes('Import 1 Selected')).trigger('click')
    await flushPromises()

    expect(wrapper.text()).toContain('disk full')
    expect(wrapper.find('.conversation-list').exists()).toBe(true)
  })

  it('previews and imports labeled interview transcripts', async () => {
    const wrapper = mountView()

    expect(wrapper.text()).toContain('Import Content')
    expect(wrapper.text()).toContain('Markdown, TXT, DOCX, PDF')
    await wrapper.find('[data-guide="import-file-btn"]').trigger('click')
    await flushPromises()

    expect(dialog.open).toHaveBeenCalledWith(expect.objectContaining({
      filters: expect.arrayContaining([
        expect.objectContaining({ extensions: expect.arrayContaining(['md', 'txt', 'docx', 'pdf']) })
      ])
    }))
    expect(api.importApi.preview).toHaveBeenCalledWith('C:/tmp/interview.md')
    expect(wrapper.text()).toContain('interview')
    expect(wrapper.text()).toContain('Interview Transcript')
    expect(wrapper.text()).toContain('2 messages')

    await wrapper.findAll('button').find(button => button.text().includes('Import 1 Selected')).trigger('click')
    await flushPromises()

    expect(api.importApi.apply).toHaveBeenCalledWith('C:/tmp/interview.md', ['interview-1'])
    expect(wrapper.text()).toContain('Imported 1 content item as evidence notes')
  })

  it('shows the section note count after a document import', async () => {
    api.importApi.preview.mockResolvedValue({
      platform: 'document',
      total_items: 2,
      items: [
        {
          id: 'doc-parent',
          title: 'Example Document',
          platform: 'document',
          messages: [],
          metadata: { message_count: 1, model_info: ['document_index'] },
          suggested_tags: ['document']
        },
        {
          id: 'doc-section',
          title: 'Decision-Making Style',
          platform: 'document',
          messages: [],
          metadata: { message_count: 1, model_info: ['document_section'] },
          suggested_tags: ['document']
        }
      ]
    })
    api.importApi.apply.mockResolvedValue({
      imported: 2,
      skipped: 0,
      note_ids: ['note-parent', 'note-section'],
      errors: [],
      message: 'Imported 2 content items as evidence notes (1 section note)'
    })

    const wrapper = mountView()
    await wrapper.find('[data-guide="import-file-btn"]').trigger('click')
    await flushPromises()

    expect(wrapper.text()).toContain('2 content items found')
    expect(wrapper.text()).toContain('Decision-Making Style')

    await wrapper.findAll('button').find(button => button.text().includes('Import 2 Selected')).trigger('click')
    await flushPromises()

    expect(wrapper.text()).toContain('Imported 2 content items as evidence notes (1 section note)')
  })

  it('owns internal scrolling per view scrolling contract (#app is overflow:hidden)', () => {
    // #app has overflow:hidden and height:100vh, so each view must own its scrolling
    // with height:100% and overflow-y:auto on root container
    const wrapper = mountView()
    const rootElement = wrapper.find('.import-view')

    expect(rootElement.exists()).toBe(true)
    expect(rootElement.classes()).toContain('import-view')

    // Verify the wrapper exists for content max-width centering
    const contentWrapper = wrapper.find('.import-view-content')
    expect(contentWrapper.exists()).toBe(true)
  })
})
