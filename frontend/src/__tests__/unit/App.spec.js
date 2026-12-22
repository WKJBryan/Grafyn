import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import App from '@/App.vue'

const { open } = vi.hoisted(() => ({ open: vi.fn() }))
vi.mock('@tauri-apps/plugin-shell', () => ({ open }))
vi.mock('@/stores/boot', () => ({
  useBootStore: () => ({ isVisible: false, initialize: vi.fn(), cleanup: vi.fn() }),
}))

describe('App link clicks', () => {
  let wrapper

  beforeEach(() => {
    open.mockClear()
    window.__TAURI_INTERNALS__ = {}
    wrapper = mount(App, {
      attachTo: document.body,
      global: { stubs: { RouterView: true, ToastNotification: true } },
    })
  })

  afterEach(() => {
    wrapper.unmount()
    delete window.__TAURI_INTERNALS__
  })

  async function click(href, onClick) {
    const link = document.createElement('a')
    link.setAttribute('href', href)
    if (onClick) link.addEventListener('click', onClick)
    document.body.append(link)
    const event = new MouseEvent('click', { bubbles: true, cancelable: true })
    link.dispatchEvent(event)
    link.remove()
    await flushPromises()
    return event
  }

  it.each(['https://example.com', 'mailto:a@example.com'])('opens %s outside the app', async (href) => {
    expect((await click(href)).defaultPrevented).toBe(true)
    expect(open).toHaveBeenCalledWith(href)
  })

  it.each(['other.md', '../other.md', '/other', ''])('does not load "%s" in the app window', async (href) => {
    expect((await click(href)).defaultPrevented).toBe(true)
    expect(open).not.toHaveBeenCalled()
  })

  it('leaves in-page anchors alone', async () => {
    expect((await click('#heading')).defaultPrevented).toBe(false)
  })

  it('ignores clicks another handler already took', async () => {
    await click('https://example.com', (event) => event.preventDefault())
    expect(open).not.toHaveBeenCalled()
  })
})
