import { describe, it, expect, vi, beforeEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import TwinEvalLab from '@/lab/TwinEvalLab.vue'

const api = vi.hoisted(() => ({
  getModelMatrix: vi.fn(),
  previewContext: vi.fn(),
  exportResults: vi.fn(),
  invoke: vi.fn(),
  listen: vi.fn(),
  unlisten: vi.fn(),
}))
vi.mock('@/api/client', () => ({ twinEval: api }))
vi.mock('@tauri-apps/api/tauri', () => ({ invoke: api.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: api.listen }))
const question = 'Which approach?\n\nA) Build now\nB) Wait'
const packet = {
  mode: 'retrieval_and_constitution',
  retrieval_items: [
    { id: 'receipt1', source_type: 'note', label: 'Exact source', snippet: 'Relevant evidence' },
  ],
  constitution_items: [],
  action_gaps: [],
  private_store_accessed: true,
}
let eventHandler
async function start(wrapper) {
  await flushPromises()
  await wrapper.find('[data-test="lab-question"]').setValue(question)
  await wrapper.find('[data-test="run-lab"]').trigger('click')
  await flushPromises()
}
async function complete(result = {}) {
  eventHandler({
    payload: {
      type: 'start',
      question: { id: 'case1', question, answer_key: null },
      context_packet: packet,
      model_keys: ['ready-model'],
    },
  })
  eventHandler({
    payload: {
      type: 'model_complete',
      result: {
        case_id: 'case1',
        model_key: 'ready-model',
        selected_option: null,
        final_answer: 'Neither until the budget is known',
        correctness_score: null,
        ...result,
      },
    },
  })
  eventHandler({ payload: { type: 'complete', skipped_models: [] } })
  await flushPromises()
}

describe('TwinEvalLab supported streaming protocol', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    api.getModelMatrix.mockResolvedValue([
      {
        key: 'ready-model',
        label: 'Ready local model',
        runner_ready: true,
        quantization: 'Q4',
        runner_model_id: 'local:ready',
      },
      {
        key: 'missing-model',
        label: 'Missing local model',
        runner_ready: false,
        runner_model_id: 'local:missing',
      },
    ])
    api.previewContext.mockResolvedValue(packet)
    api.exportResults.mockResolvedValue({ json: '[]', csv: 'case_id' })
    api.invoke.mockResolvedValue(null)
    api.listen.mockImplementation(async (_name, handler) => {
      eventHandler = handler
      return api.unlisten
    })
  })

  it('loads standalone and selects only installed models', async () => {
    const wrapper = mount(TwinEvalLab)
    await flushPromises()
    expect(wrapper.text()).toContain('Grafyn Twin Eval Lab')
    expect(wrapper.text()).toContain('retrieval + constitution context')
    expect(wrapper.text()).not.toContain('Twin Workspace')
    const checkboxes = wrapper.findAll('input[type="checkbox"]')
    expect(checkboxes[0].element.checked).toBe(true)
    expect(checkboxes[1].element.disabled).toBe(true)
  })

  it('previews shared context without requiring an answer key', async () => {
    const wrapper = mount(TwinEvalLab)
    await flushPromises()
    await wrapper.find('[data-test="lab-question"]').setValue(question)
    await wrapper.find('[data-test="preview-context"]').trigger('click')
    await flushPromises()
    expect(api.previewContext).toHaveBeenCalledWith(
      expect.objectContaining({
        raw_question: question,
        answer_key: null,
        context_mode: 'retrieval_and_constitution',
        model_keys: ['ready-model'],
        structured_output: false,
        show_reasoning_trace: true,
      })
    )
    expect(wrapper.text()).toContain('Private store accessed')
    expect(wrapper.text()).toContain('Relevant evidence')
  })

  it('sends supported sampling controls to the streaming backend', async () => {
    const wrapper = mount(TwinEvalLab)
    await flushPromises()
    const controls = wrapper.findAll('input[type="number"]')
    await controls[0].setValue(0.4)
    await controls[1].setValue(0.8)
    await start(wrapper)
    expect(api.listen).toHaveBeenCalledWith('lab-stream', expect.any(Function))
    expect(api.invoke).toHaveBeenCalledWith('run_twin_eval_lab_stream', {
      request: expect.objectContaining({
        raw_question: question,
        answer_key: null,
        temperature: 0.4,
        top_p: 0.8,
        context_mode: 'retrieval_and_constitution',
        structured_output: false,
        show_reasoning_trace: true,
      }),
    })
    expect(api.listen.mock.invocationCallOrder[0]).toBeLessThan(
      api.invoke.mock.invocationCallOrder[0]
    )
    await complete()
  })

  it('retains outside choices and exposes thinking only on request', async () => {
    const wrapper = mount(TwinEvalLab)
    await start(wrapper)
    await complete({ model_trace: 'Visible reasoning trace' })
    expect(wrapper.text()).toContain('Neither until the budget is known')
    expect(wrapper.find('.outside-tag').text()).toBe('free')
    expect(wrapper.text()).not.toContain('Visible reasoning trace')
    await wrapper.find('.trace-toggle').trigger('click')
    expect(wrapper.text()).toContain('Visible reasoning trace')
    expect(api.unlisten).toHaveBeenCalled()
    expect(wrapper.find('[data-test="run-lab"]').element.disabled).toBe(false)
  })

  it('exports recorded stream results through the backend', async () => {
    const downloadClick = vi
      .spyOn(HTMLAnchorElement.prototype, 'click')
      .mockImplementation(() => {})
    const wrapper = mount(TwinEvalLab)
    await start(wrapper)
    await complete()
    await wrapper
      .findAll('button')
      .find((button) => button.text() === 'Export JSON')
      .trigger('click')
    await flushPromises()
    expect(api.exportResults).toHaveBeenCalledWith([
      expect.objectContaining({
        model_key: 'ready-model',
        selected_option: null,
        final_answer: 'Neither until the budget is known',
      }),
    ])
    downloadClick.mockRestore()
  })

  it('surfaces streaming errors and releases the running state', async () => {
    const wrapper = mount(TwinEvalLab)
    await start(wrapper)
    eventHandler({ payload: { type: 'error', message: 'Local provider unavailable' } })
    await flushPromises()
    expect(wrapper.text()).toContain('Local provider unavailable')
    expect(wrapper.find('[data-test="run-lab"]').element.disabled).toBe(false)
    expect(api.unlisten).toHaveBeenCalled()
  })
})
