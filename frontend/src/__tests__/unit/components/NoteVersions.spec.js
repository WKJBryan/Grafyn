import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import NoteVersions from '@/components/NoteVersions.vue'

const api = vi.hoisted(() => ({ versions: vi.fn(), version: vi.fn() }))

vi.mock('@/api/client', () => ({ notes: api }))
vi.mock('@/composables/useToast', () => ({ useToast: () => ({ error: vi.fn() }) }))

const dialog = () => document.querySelector('[role="dialog"]')
const dateButtons = () => [...dialog().querySelectorAll('li button')]

describe('NoteVersions', () => {
  let wrapper

  async function mountVersions(versions) {
    api.versions.mockResolvedValue(versions)
    wrapper = mount(NoteVersions, { props: { noteId: 'n1' }, attachTo: document.body })
    await flushPromises()
  }

  beforeEach(() => {
    api.version.mockImplementation(async (_id, version) => `# Text of ${version}`)
  })

  afterEach(() => {
    wrapper.unmount()
    vi.clearAllMocks()
  })

  it('shows no button for a note without earlier versions', async () => {
    await mountVersions([])

    expect(wrapper.find('button').exists()).toBe(false)
  })

  it('opens on the newest version, shows the chosen one, and gives focus back on Escape', async () => {
    await mountVersions([
      { version: 'v2', written_at: '2026-12-22T06:05:00Z' },
      { version: 'v1', written_at: '2026-12-20T06:05:00Z' },
    ])

    await wrapper.find('button').trigger('click')
    await flushPromises()
    expect(document.activeElement).toBe(dateButtons()[0])
    expect(dialog().querySelector('h1').textContent).toBe('Text of v2')

    dateButtons()[1].click()
    await flushPromises()
    expect(api.version).toHaveBeenLastCalledWith('n1', 'v1')
    expect(dialog().querySelector('h1').textContent).toBe('Text of v1')
    expect(dateButtons().map((button) => button.getAttribute('aria-current'))).toEqual([null, 'true'])

    dateButtons()[1].dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await flushPromises()
    expect(dialog()).toBe(null)
    expect(document.activeElement).toBe(wrapper.find('button').element)
  })
})
