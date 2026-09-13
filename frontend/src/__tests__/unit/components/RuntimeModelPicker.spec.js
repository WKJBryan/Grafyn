import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import RuntimeModelPicker from '@/components/canvas/RuntimeModelPicker.vue'

const { listOllamaModels } = vi.hoisted(() => ({ listOllamaModels: vi.fn() }))
vi.mock('@/api/client', () => ({ settings: { listOllamaModels } }))
const model = id => ({ id, name: id })
const deferred = () => {
  let resolve
  let reject
  const promise = new Promise((yes, no) => { resolve = yes; reject = no })
  return { promise, resolve, reject }
}
let wrapper
function picker(props = {}) {
  wrapper = mount(RuntimeModelPicker, { props: {
    provider: 'ollama', endpoint: 'http://localhost:11434', modelValue: ['qwen3:8b'], ...props
  } })
  return wrapper
}
beforeEach(() => {
  vi.useFakeTimers()
  listOllamaModels.mockReset().mockResolvedValue([model('qwen3:8b')])
  Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'visible' })
})
afterEach(() => { wrapper?.unmount(); vi.useRealTimers() })

describe('RuntimeModelPicker', () => {
  it('keeps the selected model visible when search hides its row', async () => {
    picker()
    await flushPromises()
    await wrapper.get('input[type="search"]').setValue('another model')
    expect(wrapper.findAll('input[type="checkbox"]')).toHaveLength(0)
    expect(wrapper.get('.selected-models').text()).toContain('Selected: qwen3:8b')
    expect(wrapper.get('.selected-models button').text()).toBe('Change')
    expect(wrapper.emitted('update:modelValue')).toBeUndefined()
  })

  it('lists only installed models and preserves selection, search and scroll on polling', async () => {
    picker()
    await flushPromises()
    await wrapper.get('input[type="search"]').setValue('qwen')
    wrapper.get('.runtime-model-list').element.scrollTop = 40
    listOllamaModels.mockResolvedValue([model('qwen3:8b'), model('qwen3:14b')])
    await vi.advanceTimersByTimeAsync(3000)
    expect(wrapper.findAll('input[type="checkbox"]')).toHaveLength(2)
    expect(wrapper.get('input[type="search"]').element.value).toBe('qwen')
    expect(wrapper.get('.runtime-model-list').element.scrollTop).toBe(40)
    expect(wrapper.findAll('input[type="checkbox"]')[0].element.checked).toBe(true)
    expect(wrapper.emitted('update:modelValue')).toBeUndefined()
    expect(wrapper.emitted('validity-change').at(-1)).toEqual([true])
  })

  it('marks removed selection unavailable without silently selecting its replacement', async () => {
    picker()
    await flushPromises()
    listOllamaModels.mockResolvedValue([model('llama3:8b')])
    await vi.advanceTimersByTimeAsync(3000)
    expect(wrapper.text()).toContain('Selected model unavailable: qwen3:8b')
    expect(wrapper.emitted('update:modelValue')).toBeUndefined()
    expect(wrapper.emitted('validity-change').at(-1)).toEqual([false])
  })

  it('distinguishes unreachable from an empty installed model list and recovers', async () => {
    listOllamaModels.mockRejectedValueOnce(new Error('connection refused'))
    picker({ modelValue: [] })
    await flushPromises()
    expect(wrapper.text()).toContain('Ollama unavailable: connection refused')
    expect(wrapper.text()).not.toContain('No models installed')
    listOllamaModels.mockResolvedValue([])
    await vi.advanceTimersByTimeAsync(3000)
    expect(wrapper.text()).toContain('No models installed')
    expect(wrapper.text()).not.toContain('Ollama unavailable')
  })

  it('makes one request at a time and discards results from an obsolete endpoint', async () => {
    const old = deferred()
    const current = deferred()
    listOllamaModels.mockReturnValueOnce(old.promise).mockReturnValueOnce(current.promise)
    picker()
    await wrapper.setProps({ endpoint: 'http://other:11434' })
    await vi.advanceTimersByTimeAsync(9000)
    window.dispatchEvent(new Event('focus'))
    expect(listOllamaModels).toHaveBeenCalledTimes(1)
    old.resolve([model('obsolete')])
    await flushPromises()
    expect(listOllamaModels).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).not.toContain('obsolete')
    current.resolve([model('qwen3:8b')])
    await flushPromises()
    expect(wrapper.emitted('validity-change').at(-1)).toEqual([true])
  })

  it('ignores stale endpoint failures', async () => {
    const old = deferred()
    listOllamaModels.mockReturnValueOnce(old.promise)
    picker()
    await wrapper.setProps({ endpoint: 'http://other:11434' })
    old.reject(new Error('obsolete failure'))
    await flushPromises()
    expect(wrapper.text()).not.toContain('obsolete failure')
    expect(wrapper.emitted('validity-change').at(-1)).toEqual([true])
  })

  it('polls only while open and visible and refreshes on focus', async () => {
    picker({ open: false })
    await vi.advanceTimersByTimeAsync(6000)
    expect(listOllamaModels).not.toHaveBeenCalled()
    await wrapper.setProps({ open: true })
    await flushPromises()
    expect(listOllamaModels).toHaveBeenCalledTimes(1)
    Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'hidden' })
    document.dispatchEvent(new Event('visibilitychange'))
    window.dispatchEvent(new Event('focus'))
    await vi.advanceTimersByTimeAsync(6000)
    expect(listOllamaModels).toHaveBeenCalledTimes(1)
    Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'visible' })
    document.dispatchEvent(new Event('visibilitychange'))
    await flushPromises()
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(listOllamaModels).toHaveBeenCalledTimes(3)
    wrapper.unmount()
    wrapper = null
    window.dispatchEvent(new Event('focus'))
    await vi.advanceTimersByTimeAsync(6000)
    expect(listOllamaModels).toHaveBeenCalledTimes(3)
  })

  it('keeps runtime choice independent and requires API availability', async () => {
    picker({ provider: 'openrouter', apiModels: [model('api/model')], modelValue: ['api/model'], apiAvailable: false })
    expect(wrapper.emitted('validity-change').at(-1)).toEqual([false])
    expect(listOllamaModels).not.toHaveBeenCalled()
    await wrapper.findAll('.runtime-options button')[0].trigger('click')
    expect(wrapper.emitted('update:provider')).toEqual([['ollama']])
    await wrapper.setProps({ apiAvailable: true })
    expect(wrapper.emitted('validity-change').at(-1)).toEqual([true])
  })

  it('preserves the existing API selector through its named slot', () => {
    wrapper = mount(RuntimeModelPicker, {
      props: { provider: 'openrouter', apiModels: [model('api/model')], modelValue: ['api/model'] },
      slots: { 'api-models': '<div class="existing-api-selector">Saved presets</div>' }
    })
    expect(wrapper.get('.existing-api-selector').text()).toBe('Saved presets')
    expect(wrapper.find('input[type="search"]').exists()).toBe(false)
    expect(listOllamaModels).not.toHaveBeenCalled()
  })
})
