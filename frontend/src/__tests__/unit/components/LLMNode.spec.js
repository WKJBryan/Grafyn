import { describe, expect, it, vi } from 'vitest'
import { mount } from '@vue/test-utils'
import { nextTick } from 'vue'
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
  it('shows a friendly rounded provider-reported cost after completion', () => {
    const wrapper = mountNode({ cost_usd: 0.002341 })

    expect(wrapper.find('.response-cost').text()).toBe('$0.0023')
  })

  it('does not show a cost for legacy responses without provider usage', () => {
    const wrapper = mountNode()

    expect(wrapper.find('.response-cost').exists()).toBe(false)
  })

  it('shows the partial text and the error of a cut-off answer, and lets the user regenerate it', async () => {
    const wrapper = mountNode({ status: 'error', content: 'Half an **answer**', error: 'Interrupted' })

    expect(wrapper.find('.response-text').html()).toContain('<strong>answer</strong>')
    expect(wrapper.find('.error-message').text()).toBe('Interrupted')

    await wrapper.find('.regenerate-btn').trigger('click')
    expect(wrapper.emitted('regenerate')).toEqual([[{ tileId: 'tile-1', modelId: 'openai/gpt-4o' }]])
  })

  it('shows only the error when a failed answer has no text', () => {
    const wrapper = mountNode({ status: 'error', content: '', error: 'Rate limited' })

    expect(wrapper.find('.response-text').exists()).toBe(false)
    expect(wrapper.find('.error-message').text()).toBe('Rate limited')
  })

  it('reopens an unsent follow-up with its text', async () => {
    const wrapper = mountNode()
    await wrapper.find('.followup-btn').trigger('click')
    await wrapper.find('.followup-textarea').setValue('Tell me more')
    await wrapper.find('.followup-submit').trigger('click')
    expect(wrapper.find('.followup-overlay').exists()).toBe(false)

    const [payload, restore] = wrapper.emitted('follow-up')[0]
    expect(payload).toEqual({ tileId: 'tile-1', modelId: 'openai/gpt-4o', prompt: 'Tell me more' })
    restore()
    await nextTick()
    expect(wrapper.find('.followup-textarea').element.value).toBe('Tell me more')
  })

  it('reopens an unsent branch with its text and models', async () => {
    const wrapper = mountNode()
    await wrapper.setProps({ availableModels: [{ id: 'openai/gpt-4o', name: 'GPT-4o' }, { id: 'model-b', name: 'Model B' }] })
    await wrapper.find('.branch-btn').trigger('click')
    await wrapper.find('.branch-textarea').setValue('Go deeper')
    await wrapper.find('.models-toggle').trigger('click')
    await wrapper.findAll('.model-picker-item input')[1].setValue(true)
    await wrapper.find('.branch-submit').trigger('click')
    expect(wrapper.find('.branch-overlay').exists()).toBe(false)

    wrapper.emitted('branch')[0].at(-1)()
    await nextTick()
    expect(wrapper.find('.branch-textarea').element.value).toBe('Go deeper')
    expect(wrapper.findAll('.branch-model-tag')).toHaveLength(2)
  })

  it.each([
    ['follow-up', 'followup'],
    ['branch', 'branch']
  ])('a rejected %s keeps both its text and a newer draft', async (event, box) => {
    const wrapper = mountNode()
    const type = async (text) => {
      await wrapper.find(`.${box}-btn`).trigger('click')
      await wrapper.find(`.${box}-textarea`).setValue(text)
    }
    await type('First')
    await wrapper.find(`.${box}-submit`).trigger('click')
    await type('Second, longer draft')

    wrapper.emitted(event)[0].at(-1)()
    await nextTick()

    expect(wrapper.find(`.${box}-textarea`).element.value).toBe('First\n\nSecond, longer draft')
  })

  it('names every model in the branch box without its provider', async () => {
    const wrapper = mountNode()
    await wrapper.setProps({
      modelId: 'llama3.1:8b',
      availableModels: [
        { id: 'llama3.1:8b', name: 'llama3.1:8b' },
        { id: 'qwen3:8b', name: 'qwen3:8b' },
        { id: 'openai/gpt-4o', name: 'OpenAI: GPT-4o' }
      ]
    })
    await wrapper.find('.branch-btn').trigger('click')
    await wrapper.find('.models-toggle').trigger('click')
    for (const input of wrapper.findAll('.model-picker-item input')) await input.setValue(true)

    expect(wrapper.findAll('.branch-model-tag').map(tag => tag.text())).toEqual(['llama3.1:8b', 'qwen3:8b', 'GPT-4o'])
  })

  it('removes resize listeners on unmount if a resize is in progress', async () => {
    const addSpy = vi.spyOn(document, 'addEventListener')
    const removeSpy = vi.spyOn(document, 'removeEventListener')
    const wrapper = mountNode()

    await wrapper.find('.resize-handle').trigger('mousedown')

    const moveCall = addSpy.mock.calls.find(([evt]) => evt === 'mousemove')
    const upCall = addSpy.mock.calls.find(([evt]) => evt === 'mouseup')
    expect(moveCall).toBeTruthy()
    expect(upCall).toBeTruthy()

    wrapper.unmount()

    expect(removeSpy).toHaveBeenCalledWith('mousemove', moveCall[1])
    expect(removeSpy).toHaveBeenCalledWith('mouseup', upCall[1])

    addSpy.mockRestore()
    removeSpy.mockRestore()
  })
})
