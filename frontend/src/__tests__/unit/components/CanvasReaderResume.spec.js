import { describe, expect, it, vi } from 'vitest'
import { defineComponent, nextTick, ref } from 'vue'
import { mount } from '@vue/test-utils'
import { useCanvasReader } from '@/components/canvas/useCanvasReader'

function mountHarness(setupReader) {
  return mount(defineComponent({ setup() { setupReader(); return () => null } }))
}

describe('Reader session resume', () => {
  it('persists selection and scroll to the old session and restores its unsent draft after a switch', async () => {
    const first = { id: 'session-A' }
    const session = ref(first)
    const firstNode = { tileId: 'tile-A', modelId: 'local:model', response: { content: 'A' } }
    const secondNode = { tileId: 'tile-B', modelId: 'other', response: { content: 'B' } }
    const nodes = ref([firstNode])
    const store = { updateReaderState: vi.fn() }
    let reader
    const wrapper = mountHarness(() => {
      reader = useCanvasReader({ session, nodes, selectedNodes: ref([]), store, emit: vi.fn(), availableWidth: ref(1200) })
    })
    reader.openReader('tile-A', 'local:model', 'branch')
    reader.branchDraft.value = { prompt: 'Unsent thought', contextMode: 'full_history' }
    reader.readerState.value = { ...reader.readerState.value, width: 520, scroll_positions: { 'tile-A:local:model': 321 } }
    await nextTick()
    session.value = { id: 'session-B' }
    nodes.value = [secondNode]
    await nextTick()
    expect(store.updateReaderState.mock.calls.some(([state, id]) => id === 'session-A' && state.scroll_positions['tile-A:local:model'] === 321)).toBe(true)
    expect(reader.branchDraft.value.prompt).toBe('')
    nodes.value = [firstNode]
    session.value = first
    await nextTick()
    expect(reader.readerState.value).toMatchObject({ width: 520, active_response: { tile_id: 'tile-A', model_id: 'local:model' }, scroll_positions: { 'tile-A:local:model': 321 } })
    expect(reader.branchDraft.value.prompt).toBe('Unsent thought')
    wrapper.unmount()
  })

  it('closes the reader and removes selection/scroll when its response is deleted', async () => {
    const nodes = ref([{ tileId: 'tile', modelId: 'model', response: {} }])
    let reader
    const wrapper = mountHarness(() => {
      reader = useCanvasReader({ session: ref({ id: 'session' }), nodes, selectedNodes: ref([]), store: {}, emit: vi.fn(), availableWidth: ref(1200) })
    })
    reader.openReader('tile', 'model')
    reader.readerState.value.scroll_positions = { 'tile:model': 80 }
    await nextTick()
    nodes.value = []
    await nextTick()
    expect(reader.readerState.value).toMatchObject({ mode: 'closed', active_response: null, selected_responses: [], scroll_positions: {} })
    wrapper.unmount()
  })
})
