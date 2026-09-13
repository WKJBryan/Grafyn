import { describe, expect, it } from 'vitest'
import { mount } from '@vue/test-utils'
import { nextTick } from 'vue'
import CanvasReader from '@/components/canvas/CanvasReader.vue'
import { restoreReaderState, readerWidth } from '@/components/canvas/readerState'
import { arrangeCanvas, canvasBounds, findFreePosition, fitViewport, overlaps } from '@/components/canvas/canvasGeometry'

const node = (modelId = 'local:model') => ({ tileId: 'tile', modelId, prompt: 'Question', response: {
  status: 'completed', model_name: modelId, content: '# Answer\n\n| Claim | Evidence |\n| --- | --- |\n| A | B |\n\n<script>danger()</script>',
  position: { x: 300, y: 20, width: 280, height: 200 }
} })
function reader(overrides = {}) {
  const nodes = [node(), node('second')]
  const state = restoreReaderState({ mode: 'dock', active_response: { tile_id: 'tile', model_id: 'local:model' }, selected_responses: nodes.map(item => ({ tile_id: item.tileId, model_id: item.modelId })) }, nodes)
  const wrapper = mount(CanvasReader, { props: { state, activeResponse: nodes[0], responses: nodes, draft: { prompt: '', contextMode: 'full_history' }, ...overrides } })
  return wrapper
}

describe('Canvas reading workspace', () => {
  it('renders sanitized Markdown and tables inside the independent scrolling reader', () => {
    const wrapper = reader()
    expect(wrapper.find('.reader-markdown table').exists()).toBe(true)
    expect(wrapper.find('.reader-markdown script').exists()).toBe(false)
    expect(wrapper.find('.reader-response h3').text()).toBe('local:model')
    wrapper.unmount()
  })

  it('keeps the same composer and scroll state across dock and expanded presentations', async () => {
    const wrapper = reader()
    const scroller = wrapper.find('.reader-markdown')
    scroller.element.scrollTop = 140
    await scroller.trigger('scroll')
    const state = wrapper.emitted('update:state').at(-1)[0]
    await wrapper.setProps({ state })
    await wrapper.find('textarea').setValue('Keep my draft')
    const draft = wrapper.emitted('update:draft').at(-1)[0]
    await wrapper.setProps({ draft, state: { ...state, mode: 'expanded', tab: 'branch' } })
    expect(wrapper.find('textarea').element.value).toBe('Keep my draft')
    expect(wrapper.find('.reader-markdown').element.scrollTop).toBe(140)
    await wrapper.find('.reader-composer button').trigger('click')
    expect(wrapper.emitted('branch')[0]).toEqual(['tile', 'local:model', 'Keep my draft', 'full_history', ['local:model']])
    expect(wrapper.find('textarea').element.value).toBe('Keep my draft')
    wrapper.unmount()
  })

  it('compares exactly two selected responses in the expanded workspace', async () => {
    const wrapper = reader()
    await wrapper.findAll('.reader-tabs button')[1].trigger('click')
    const state = wrapper.emitted('update:state').at(-1)[0]
    expect(state.mode).toBe('expanded')
    await wrapper.setProps({ state })
    expect(wrapper.findAll('.reader-response')).toHaveLength(2)
    await wrapper.setProps({ responses: [node()] })
    expect(wrapper.findAll('.reader-tabs button')[1].attributes('disabled')).toBeDefined()
    wrapper.unmount()
  })

  it('resizes by keyboard and expands when the available canvas becomes narrow', async () => {
    const wrapper = reader()
    await wrapper.find('[role="separator"]').trigger('keydown', { key: 'ArrowLeft' })
    expect(wrapper.emitted('update:state').at(-1)[0].width).toBe(460)
    await wrapper.setProps({ availableWidth: 600 })
    await nextTick()
    expect(wrapper.emitted('update:state').at(-1)[0].mode).toBe('expanded')
    expect(readerWidth(9000, 1100)).toBe(780)
    wrapper.unmount()
  })

  it('ignores deleted references and invalid scroll offsets on resume', () => {
    const state = restoreReaderState({ mode: 'dock', width: 10000, active_response: { tile_id: 'gone', model_id: 'gone' }, scroll_positions: { gone: 99, 'tile:local:model': -1 } }, [node()], 900)
    expect(state).toMatchObject({ mode: 'closed', active_response: null, width: 580, scroll_positions: {} })
  })
})

describe('Canvas card geometry', () => {
  it('fits all 200 cards in a tall session at an overview zoom', () => {
    const bounds = Array.from({ length: 200 }, (_, i) => ({ x: 400, y: i * 300, width: 400, height: 250 }))
    const viewport = fitViewport(bounds, 1200, 900)
    expect(viewport.zoom).toBeLessThan(0.1)
    expect(bounds.every(card => card.y * viewport.zoom + viewport.y >= 0 &&
      (card.y + card.height) * viewport.zoom + viewport.y <= 900)).toBe(true)
  })
  it('places a new card without moving existing user positions', () => {
    const occupied = [{ x: 400, y: 30, width: 280, height: 600 }, { x: 400, y: 700, width: 500, height: 300 }]
    const before = structuredClone(occupied)
    const result = findFreePosition({ x: 420, y: 50, width: 280, height: 200 }, occupied)
    expect(occupied).toEqual(before)
    expect(occupied.every(item => !overlaps(result, item))).toBe(true)
  })

  it('arranges variable-size branches without overlap and fits every outer card bound', () => {
    const tiles = [
      { id: 'root', position: { x: 0, y: 0, width: 500, height: 400 }, responses: { a: { position: { width: 600, height: 800 } }, b: { position: { width: 280, height: 200 } } } },
      { id: 'child', parent_tile_id: 'root', parent_model_id: 'a', position: {}, responses: { a: { position: {} } } }
    ]
    const positions = Object.values(arrangeCanvas(tiles, [{ id: 'debate', position: { width: 700, height: 500 } }]))
    expect(positions.every((item, index) => positions.slice(index + 1).every(other => !overlaps(item, other, 0)))).toBe(true)
    const viewport = fitViewport(positions, 1280, 900)
    for (const bounds of positions) {
      expect(bounds.x * viewport.zoom + viewport.x).toBeGreaterThanOrEqual(0)
      expect((bounds.x + bounds.width) * viewport.zoom + viewport.x).toBeLessThanOrEqual(1280)
      expect((bounds.y + bounds.height) * viewport.zoom + viewport.y).toBeLessThanOrEqual(900)
    }
    expect(canvasBounds(tiles)[0]).toMatchObject({ width: 500, height: 400 })
  })
})
