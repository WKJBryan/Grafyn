import { beforeEach, afterEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { flushPromises } from '@vue/test-utils'
import { useCanvasStore } from '@/stores/canvas'
import { canvas } from '@/api/client'

vi.mock('@/api/client', () => ({ canvas: { get: vi.fn(), update: vi.fn(), updateViewport: vi.fn() }, twin: {} }))
const session = id => ({ id, prompt_tiles: [], debates: [], viewport: { x: 0, y: 0, zoom: 1 } })
beforeEach(() => { setActivePinia(createPinia()); vi.clearAllMocks(); vi.useFakeTimers() })
afterEach(() => vi.useRealTimers())

describe('session-scoped Canvas resume', () => {
  it('flushes outgoing view state before switching and saves both sessions', async () => {
    const store = useCanvasStore()
    store.currentSession = session('A')
    canvas.get.mockResolvedValue(session('B'))
    store.updateViewport({ x: 40, y: 50, zoom: 0.5 })
    store.updateReaderState({ mode: 'expanded', width: 440 }, 'A')
    await store.loadSession('B')
    store.updateViewport({ x: 10, y: 0, zoom: 1 })
    await store.flushPendingState()
    expect(canvas.updateViewport.mock.calls).toEqual([
      ['A', { x: 40, y: 50, zoom: 0.5 }], ['B', { x: 10, y: 0, zoom: 1 }]
    ])
    expect(canvas.update).toHaveBeenCalledWith('A', { reader_state: { mode: 'expanded', width: 440 } })
  })
  it('discards an older session load that finishes after the latest selection', async () => {
    const store = useCanvasStore()
    let finishA
    canvas.get.mockImplementation(id => id === 'A' ? new Promise(resolve => { finishA = resolve }) : Promise.resolve(session('B')))
    const oldLoad = store.loadSession('A')
    await flushPromises()
    await store.loadSession('B')
    finishA(session('A'))
    await oldLoad
    expect(store.currentSession.id).toBe('B')
  })
})
