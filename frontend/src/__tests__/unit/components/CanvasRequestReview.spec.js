import { describe, it, expect, vi } from 'vitest'
import { mount } from '@vue/test-utils'
import ContextReceiptView from '@/components/canvas/ContextReceiptView.vue'
import SynthesisInsertDialog from '@/components/canvas/SynthesisInsertDialog.vue'
import { promptRequest, rememberedRuntime } from '@/components/canvas/promptRequest'

describe('Canvas request review', () => {
  it('serializes the same local request for review and send and disables web', () => {
    const input = { prompt: 'Compare costs', models: ['qwen'], runtimeProvider: 'ollama', webSearch: true }
    const reviewed = promptRequest(input)
    const submitted = promptRequest({ ...input, preparedContextId: 'receipt-1' })
    expect(submitted).toEqual({ ...reviewed, prepared_context_id: 'receipt-1' })
    expect(submitted.web_search).toBe(false)
  })
  it('does not silently replace a remembered model that may be unavailable', () => {
    const storage = { getItem: vi.fn(() => JSON.stringify({ provider: 'ollama', models: ['removed'] })) }
    expect(rememberedRuntime({ ollama_model: 'new' }, storage).models).toEqual(['removed'])
  })
  it('makes legacy missing receipts and retrieval errors distinct', () => {
    const old = mount(ContextReceiptView)
    expect(old.text()).toContain('Not recorded')
    const error = mount(ContextReceiptView, { props: { receipt: { status: 'error', provider: 'ollama', models: ['qwen'], error: 'Index unavailable' } } })
    expect(error.text()).toContain('Index unavailable')
    expect(error.text()).not.toContain('No matching notes')
  })
  it('requires explicit insertion and rejects unknown synthesis source targets', async () => {
    const wrapper = mount(SynthesisInsertDialog, { props: {
      content: 'Draft [SOURCE:wrong]', sources: [{ response_id: 'known', model_id: 'qwen', tile_id: 'source' }]
    } })
    expect(wrapper.emitted('insert')).toBeUndefined()
    expect(wrapper.find('.btn-primary').attributes('disabled')).toBeDefined()
    await wrapper.find('textarea').setValue('Revised [SOURCE:known]')
    await wrapper.find('.btn-primary').trigger('click')
    expect(wrapper.emitted('insert')[0]).toEqual(['Revised [SOURCE:known]'])
    expect(wrapper.props('content')).toBe('Draft [SOURCE:wrong]')
  })
})
