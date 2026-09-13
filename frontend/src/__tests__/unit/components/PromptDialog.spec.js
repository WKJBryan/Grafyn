import { describe, expect, it, vi, beforeEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import PromptDialog from '@/components/canvas/PromptDialog.vue'
import { canvas } from '@/api/client'

vi.mock('@/api/client', () => ({
  settings: { listOllamaModels: vi.fn(async () => [{ id: 'llama3.1:8b', name: 'llama3.1:8b' }]) },
  canvas: { preparePrompt: vi.fn() }
}))
beforeEach(() => localStorage.clear())
function mountDialog(props = {}) {
  return mount(PromptDialog, {
    props: {
      models: [{ id: 'openai/gpt-4o', name: 'GPT-4o', context_length: 128000 }],
      twinIdentity: { name: 'Alex Chen', role: 'founder deciding from product evidence' },
      ...props
    },
    global: {
      stubs: {
        ModelSelector: {
          props: ['modelValue', 'presets'],
          emits: ['update:modelValue', 'create-preset'],
          template: `
            <div>
              <div class="preset-props">{{ presets.length }}</div>
              <div class="selection-props">{{ modelValue.length }}</div>
              <button class="model-selector-stub" @click="$emit('update:modelValue', ['openai/gpt-4o'])" />
              <button class="create-preset-stub" @click="$emit('create-preset', { name: 'Fast trio', modelIds: ['openai/gpt-4o'] })" />
            </div>
          `
        },
        ContextBudgetDisplay: {
          template: '<div class="budget-stub" />'
        }
      }
    }
  })
}

describe('PromptDialog', () => {
  it('retains typed text while a submission is pending or rejected', async () => {
    const wrapper = mountDialog({ ollamaModel: 'llama3.1:8b', initialPrompt: 'Session description' })
    await flushPromises()
    await wrapper.find('#prompt').setValue('My edited idea')
    await wrapper.setProps({ hidden: true })
    expect(wrapper.find('#prompt').exists()).toBe(false)
    await wrapper.setProps({ hidden: false })
    expect(wrapper.find('#prompt').element.value).toBe('My edited idea')
  })
  it('discards stale context reviews after text or vault inputs change', async () => {
    let finish
    canvas.preparePrompt.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const wrapper = mountDialog({ sessionId: 's', ollamaModel: 'llama3.1:8b' })
    await flushPromises()
    await wrapper.find('#prompt').setValue('Original idea')
    await wrapper.findAll('button').find(button => button.text() === 'Review context').trigger('click')
    await wrapper.find('#prompt').setValue('Changed idea')
    finish({ id: 'stale', receipt: { status: 'included', provider: 'ollama' } })
    await flushPromises()
    expect(wrapper.find('.context-receipt').exists()).toBe(false)
    canvas.preparePrompt.mockResolvedValueOnce({ id: 'fresh', receipt: { status: 'included', provider: 'ollama' } })
    await wrapper.findAll('button').find(button => button.text() === 'Review context').trigger('click')
    await flushPromises()
    expect(wrapper.find('.context-receipt').exists()).toBe(true)
    await wrapper.setProps({ contextRevision: 'vault-changed' })
    expect(wrapper.find('.context-receipt').exists()).toBe(false)
  })
  it('clarifies that vault notes context is not live web search', () => {
    const wrapper = mountDialog()

    expect(wrapper.text()).toContain('Vault Notes (relevant notes)')
    expect(wrapper.find('#contextMode option[value="knowledge_search"]').text()).toContain('Vault Notes')
  })

  it('shows Twin context mode and emits simulation mode by default', async () => {
    const wrapper = mountDialog({ twinLlmProvider: 'ollama', ollamaModel: 'llama3.1:8b' })

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('What should my twin consider?')
    await wrapper.find('#contextMode').setValue('twin')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.text()).toContain('Twin (notes + user records)')
    expect(wrapper.text()).toContain('Twin Answer Mode')
    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      contextMode: 'twin',
      twinAnswerMode: 'simulation',
      runtimeProvider: 'ollama'
    })
  })

  it('lets twin prompts choose Private Local runtime and disables live web search', async () => {
    const wrapper = mountDialog({
      twinLlmProvider: 'openrouter',
      ollamaModel: 'llama3.1:8b',
      smartWebSearch: true,
      openRouterConfigured: true
    })

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('Use my twin records and latest context')
    await wrapper.find('#contextMode').setValue('twin')
    await wrapper.findAll('.runtime-options button').find(button => button.text() === 'Private Local').trigger('click')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.text()).toContain('Private Local')
    expect(wrapper.find('.web-search-hint').text()).toContain('selected Ollama runtime')
    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      contextMode: 'twin',
      runtimeProvider: 'ollama',
      models: ['llama3.1:8b'],
      webSearch: false
    })
  })

  it('lets twin prompts choose API runtime with selected model context', async () => {
    const wrapper = mountDialog({
      twinLlmProvider: 'ollama',
      ollamaModel: 'llama3.1:8b',
      smartWebSearch: true,
      openRouterConfigured: true
    })

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('Use my twin records with the selected API model')
    await wrapper.find('#contextMode').setValue('twin')
    await wrapper.findAll('.runtime-options button').find(button => button.text() === 'API').trigger('click')
    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.findAll('.runtime-options button').find(button => button.text() === 'API').attributes('disabled')).toBeUndefined()
    expect(wrapper.find('.web-search-hint').text()).not.toContain('selected Ollama runtime')
    expect(wrapper.text()).toContain('sent to the API provider')
    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      contextMode: 'twin',
      runtimeProvider: 'openrouter',
      models: ['openai/gpt-4o']
    })
  })

  it('blocks Private Local twin prompts when no Ollama model is configured', async () => {
    const wrapper = mountDialog({
      twinLlmProvider: 'ollama',
      ollamaModel: '',
      runtimeChoice: { provider: 'ollama', models: [] }
    })

    await wrapper.find('#prompt').setValue('Use my twin records')
    await wrapper.find('#contextMode').setValue('twin')

    expect(wrapper.text()).toContain('Private Local')
    expect(wrapper.find('.btn-primary').attributes('disabled')).toBeDefined()
  })

  it('asks for Twin Identity inline before running Simulation', async () => {
    const wrapper = mountDialog({
      twinLlmProvider: 'ollama',
      ollamaModel: 'llama3.1:8b',
      twinIdentity: { name: '', role: '' }
    })

    await wrapper.find('#prompt').setValue('Simulate my likely response')
    await wrapper.find('#contextMode').setValue('twin')

    expect(wrapper.text()).toContain('Twin Identity')
    expect(wrapper.text()).toContain('Who should this twin be?')
    expect(wrapper.text()).toContain('What work or role should this twin reason from?')
    expect(wrapper.find('.btn-primary').attributes('disabled')).toBeDefined()

    await wrapper.find('#inlineTwinName').setValue('Alex Chen')
    await wrapper.find('#inlineTwinRole').setValue('founder deciding from product evidence')
    await flushPromises()
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      contextMode: 'twin',
      twinAnswerMode: 'simulation',
      twinIdentitySetup: {
        twin_name: 'Alex Chen',
        twin_role: 'founder deciding from product evidence'
      }
    })
  })

  it('allows Twin Simulation after identity name and role are configured', async () => {
    const wrapper = mountDialog({
      twinLlmProvider: 'ollama',
      ollamaModel: 'llama3.1:8b',
      twinIdentity: { name: 'Alex Chen', role: 'founder deciding from product evidence' }
    })

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('Simulate my likely response')
    await wrapper.find('#contextMode').setValue('twin')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      contextMode: 'twin',
      twinAnswerMode: 'simulation'
    })
  })

  it('emits simulation mode when selected', async () => {
    const wrapper = mountDialog({ twinLlmProvider: 'ollama', ollamaModel: 'llama3.1:8b' })

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('Simulate my likely response')
    await wrapper.find('#contextMode').setValue('twin')
    await wrapper.findAll('.segmented-control button').find(button => button.text() === 'Simulation').trigger('click')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      contextMode: 'twin',
      twinAnswerMode: 'simulation'
    })
  })

  it('sets Decision mode to Twin Simulation and emits decision metadata', async () => {
    const wrapper = mountDialog({ twinLlmProvider: 'ollama', ollamaModel: 'llama3.1:8b' })

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.findAll('.segmented-control button').find(button => button.text() === 'Decision').trigger('click')
    await wrapper.find('#prompt').setValue('Should Grafyn build Decision Mirror first?')
    await wrapper.find('#decisionOptions').setValue('Decision Mirror\nTopology')
    await wrapper.find('#decisionStakes').setValue('Product direction')
    await wrapper.find('#decisionLeaning').setValue('Decision Mirror')
    await wrapper.find('#decisionReviewDate').setValue('2026-05-15')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      promptType: 'decision',
      contextMode: 'twin',
      twinAnswerMode: 'simulation',
      runtimeProvider: 'ollama',
      systemPrompt: null,
      decisionMetadata: {
        decision: 'Should Grafyn build Decision Mirror first?',
        options: ['Decision Mirror', 'Topology'],
        stakes: 'Product direction',
        initial_leaning: 'Decision Mirror',
        review_date: '2026-05-15'
      }
    })
    expect(wrapper.text()).not.toContain('Add system prompt')
    expect(wrapper.text()).toContain('The concrete choices the Twin should compare')
    expect(wrapper.text()).toContain('What is materially at risk')
    expect(wrapper.text()).toContain('Your starting bias')
    expect(wrapper.text()).toContain('When to revisit the outcome')
    expect(wrapper.text()).toContain('Run Decision Mirror')
  })

  it('allows Advisor mode to be selected explicitly', async () => {
    const wrapper = mountDialog({ twinLlmProvider: 'ollama', ollamaModel: 'llama3.1:8b' })

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('Give me the structured card')
    await wrapper.find('#contextMode').setValue('twin')
    await wrapper.findAll('.segmented-control button').find(button => button.text() === 'Advisor').trigger('click')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      contextMode: 'twin',
      twinAnswerMode: 'advisor'
    })
  })

  it('places thinking config above context mode for prompt and decision flows', async () => {
    const wrapper = mountDialog()

    expect(wrapper.html().indexOf('Thinking level')).toBeLessThan(wrapper.html().indexOf('Context Mode'))

    await wrapper.findAll('.segmented-control button').find(button => button.text() === 'Decision').trigger('click')
    expect(wrapper.html().indexOf('Thinking level')).toBeLessThan(wrapper.html().indexOf('Context Mode'))
  })

  it('clears custom system prompt when switching into Decision mode', async () => {
    const wrapper = mountDialog({ twinLlmProvider: 'ollama', ollamaModel: 'llama3.1:8b' })

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('input[type="checkbox"]').setValue(true)
    await wrapper.find('textarea.system-input').setValue('Use this custom system prompt')
    await wrapper.findAll('.segmented-control button').find(button => button.text() === 'Decision').trigger('click')
    await wrapper.find('#prompt').setValue('Accept or decline the grant?')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      promptType: 'decision',
      systemPrompt: null
    })
    expect(wrapper.text()).not.toContain('Add system prompt')
  })

  it('submits web search enabled for freshness-sensitive prompts when Canvas auto-search is on', async () => {
    const wrapper = mountDialog({
      smartWebSearch: true,
      openRouterConfigured: true
    })

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('What is the latest version of Node.js?')
    await wrapper.vm.$nextTick()
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.emitted('submit')[0][0].webSearch).toBe(true)
    expect(wrapper.find('.web-search-hint').text()).toContain('Live web search will run for this prompt')
  })

  it('keeps web search off for self-contained prompts even when Canvas auto-search is on', async () => {
    const wrapper = mountDialog({
      smartWebSearch: true,
      openRouterConfigured: true
    })

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('Explain recursion in simple terms')
    await wrapper.vm.$nextTick()
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.emitted('submit')[0][0].webSearch).toBe(false)
    expect(wrapper.find('.web-search-hint').text()).toContain('will stay off')
  })

  it('submits web search disabled when Canvas auto-search is off', async () => {
    const wrapper = mountDialog({
      smartWebSearch: false,
      openRouterConfigured: true
    })

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('What is the latest version of Node.js?')
    await wrapper.vm.$nextTick()
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.emitted('submit')[0][0].webSearch).toBe(false)
    expect(wrapper.find('.web-search-hint').text()).toContain('Enable Canvas Web Search in Settings')
  })

  it('shows that live web search is off when OpenRouter is unavailable', () => {
    const wrapper = mountDialog({ smartWebSearch: true, openRouterConfigured: false })

    expect(wrapper.find('.web-search-hint').text()).toContain('OpenRouter is not configured')
    expect(wrapper.find('.web-search-hint').classes()).toContain('disabled')
  })

  it('passes presets into the selector and starts with no selected models', () => {
    const wrapper = mountDialog({
      presets: [{ id: 'preset-1', name: 'Fast', model_ids: ['openai/gpt-4o'] }]
    })

    expect(wrapper.find('.preset-props').text()).toBe('1')
    expect(wrapper.find('.selection-props').text()).toBe('0')
  })

  it('forwards preset creation events from the selector', async () => {
    const wrapper = mountDialog()

    await wrapper.find('.create-preset-stub').trigger('click')

    expect(wrapper.emitted('create-preset')).toEqual([
      [{ name: 'Fast trio', modelIds: ['openai/gpt-4o'] }]
    ])
  })

  it('emits default and selected reasoning effort from thinking config', async () => {
    const wrapper = mountDialog()

    await flushPromises()
    if (wrapper.find('.model-selector-stub').exists()) await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('Reason through this plan')

    expect(wrapper.find('.reasoning-hint').text()).toContain('Higher reasoning may cost more')
    await wrapper.find('.btn-primary').trigger('click')
    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      reasoningEffort: 'none'
    })

    await wrapper.find('#reasoningEffort').setValue('4')
    await wrapper.find('.btn-primary').trigger('click')
    expect(wrapper.emitted('submit')[1][0]).toMatchObject({
      reasoningEffort: 'high'
    })
  })
})
