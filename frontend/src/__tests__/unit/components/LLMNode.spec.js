import { describe, expect, it, vi } from 'vitest'
import { mount } from '@vue/test-utils'
import LLMNode from '@/components/canvas/LLMNode.vue'

function mountNode(response = {}) {
  return mount(LLMNode, {
    props: {
      tileId: 'tile-1',
      modelId: 'openai/gpt-4o',
      response: {
        status: 'completed',
        content: 'Hello world',
        position: { x: 0, y: 0, width: 280, height: 200 },
        color: '#7c5cff',
        ...response
      }
    },
    global: {
      stubs: {
        GIcon: { template: '<span />' }
      }
    }
  })
}

describe('LLMNode', () => {
  it('uses the stored outer height and converts resize deltas through canvas zoom', async () => {
    const wrapper = mountNode()
    await wrapper.setProps({ zoom: 0.5 })
    expect(wrapper.attributes('style')).toContain('height: 200px')
    expect(wrapper.attributes('style')).not.toContain('min-height')
    await wrapper.find('.resize-handle').trigger('mousedown', { clientX: 100, clientY: 100 })
    document.dispatchEvent(new MouseEvent('mousemove', { clientX: 120, clientY: 140 }))
    expect(wrapper.emitted('drag').at(-1)[2]).toMatchObject({ width: 320, height: 280 })
    document.dispatchEvent(new MouseEvent('mouseup'))
    wrapper.unmount()
  })

  it('shows a friendly rounded provider-reported cost after completion', () => {
    const wrapper = mountNode({ cost_usd: 0.002341 })

    expect(wrapper.find('.response-cost').text()).toBe('$0.0023')
  })

  it('does not show a cost for legacy responses without provider usage', () => {
    const wrapper = mountNode()

    expect(wrapper.find('.response-cost').exists()).toBe(false)
  })

  it('removes resize listeners on unmount if a resize is in progress', async () => {
    const addSpy = vi.spyOn(document, 'addEventListener')
    const removeSpy = vi.spyOn(document, 'removeEventListener')
    const wrapper = mountNode()

    await wrapper.find('.resize-handle').trigger('mousedown')

    const moveCall = addSpy.mock.calls.find(([evt, fn]) => evt === 'mousemove' && fn.name === 'onResize')
    const upCall = addSpy.mock.calls.find(([evt, fn]) => evt === 'mouseup' && fn.name === 'stopResize')
    expect(moveCall).toBeTruthy()
    expect(upCall).toBeTruthy()

    wrapper.unmount()

    expect(removeSpy).toHaveBeenCalledWith('mousemove', moveCall[1])
    expect(removeSpy).toHaveBeenCalledWith('mouseup', upCall[1])

    addSpy.mockRestore()
    removeSpy.mockRestore()
  })
})
