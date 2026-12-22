import { describe, expect, it } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import PromptDialog from '@/components/canvas/PromptDialog.vue'
import ModelSelector from '@/components/canvas/ModelSelector.vue'

function mountDialog(props = {}, options = {}) {
  return mount(PromptDialog, {
    ...options,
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
        }
      }
    }
  })
}

describe('PromptDialog', () => {
  it('locks its fields while the prompt is being sent', async () => {
    const wrapper = mountDialog({ sending: true })
    const lockedBy = () => wrapper.find('#prompt').element.closest('[inert="true"]')
    expect(lockedBy()).not.toBeNull()

    await wrapper.setProps({ sending: false })
    expect(lockedBy()).toBeNull()
  })

  it('puts the cursor back in the prompt after a rejection', async () => {
    const wrapper = mountDialog({ sending: true }, { attachTo: document.body })

    await wrapper.setProps({ sending: false })
    await flushPromises()

    expect(document.activeElement).toBe(wrapper.find('#prompt').element)
    wrapper.unmount()
  })

  it('clarifies that vault notes context is not live web search', () => {
    const wrapper = mountDialog()

    expect(wrapper.text()).toContain('Vault Notes (relevant notes)')
    expect(wrapper.find('#contextMode option[value="knowledge_search"]').text()).toContain('Vault Notes')
  })

  it('describes knowledge search as full branch then summary with notes only when needed', async () => {
    const wrapper = mountDialog()

    await wrapper.find('#contextMode').setValue('knowledge_search')

    expect(wrapper.find('.context-mode-hint').text()).toBe(
      'Full branch until it gets long, then a summary; notes only if this hop needs them.'
    )
  })

  it('describes compact as summarizing the branch now even if short', async () => {
    const wrapper = mountDialog({
      branchContext: { parentTileId: 'tile-1', parentModelId: 'openai/gpt-4o' }
    })

    await wrapper.find('#contextMode').setValue('compact')

    expect(wrapper.find('.context-mode-hint').text()).toBe(
      'Summarize the branch now, even if it is short.'
    )
  })

  it('keeps twin meaning and names session memory as the branch dream', async () => {
    const wrapper = mountDialog()

    await wrapper.find('#contextMode').setValue('twin')

    expect(wrapper.find('.context-mode-hint').text()).toBe(
      'Retrieves relevant notes plus approved user records and relevant candidate records from Twin Review. Session memory is the branch dream when one exists.'
    )
  })

  it('keeps a reply to a local debate on Ollama and lets the user pick an installed model', async () => {
    const wrapper = mountDialog({
      models: [{ id: 'qwen3:14b', name: 'qwen3:14b' }],
      branchContext: { parentDebateId: 'debate-1', isLocal: true },
      twinLlmProvider: 'ollama',
      ollamaModel: 'llama3.1:8b'
    })

    expect(wrapper.find('.context-mode-hint').text()).toBe('The debate recap and your prompt')
    expect(wrapper.findAll('.runtime-toggle button').map(button => button.element.disabled)).toEqual([false, true])
    await wrapper.find('#prompt').setValue('What is the latest news on this?')
    await wrapper.find('#prompt').trigger('keydown', { key: 'Enter', ctrlKey: true })
    expect(wrapper.emitted('submit')).toBeUndefined()

    await wrapper.findComponent(ModelSelector).vm.$emit('update:modelValue', ['qwen3:14b'])
    await wrapper.find('#prompt').trigger('keydown', { key: 'Enter', ctrlKey: true })

    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      models: ['qwen3:14b'], contextMode: 'none', twinLlmProvider: 'ollama', webSearch: false
    })
  })

  it('sends no provider for a plain reply to a cloud debate', async () => {
    const wrapper = mountDialog({
      branchContext: { parentDebateId: 'debate-1', isLocal: false },
      twinLlmProvider: 'ollama'
    })

    await wrapper.find('#prompt').setValue('Go on')
    await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').trigger('keydown', { key: 'Enter', ctrlKey: true })

    expect(wrapper.emitted('submit')[0][0]).toMatchObject({ models: ['openai/gpt-4o'], twinLlmProvider: null })
  })

  it('shows Twin context mode and emits simulation mode by default', async () => {
    const wrapper = mountDialog({ twinLlmProvider: 'ollama', ollamaModel: 'llama3.1:8b' })

    await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('What should my twin consider?')
    await wrapper.find('#contextMode').setValue('twin')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.text()).toContain('Twin (notes + user records)')
    expect(wrapper.text()).toContain('Twin Answer Mode')
    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      contextMode: 'twin',
      twinAnswerMode: 'simulation',
      twinLlmProvider: 'ollama'
    })
  })

  it('lets twin prompts choose Private Local runtime and disables live web search', async () => {
    const wrapper = mountDialog({
      twinLlmProvider: 'openrouter',
      ollamaModel: 'llama3.1:8b',
      smartWebSearch: true,
      openRouterConfigured: true
    })

    await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('Use my twin records and latest context')
    await wrapper.find('#contextMode').setValue('twin')
    await wrapper.findAll('.runtime-toggle button').find(button => button.text() === 'Private Local').trigger('click')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.text()).toContain('Context Runtime')
    expect(wrapper.find('.web-search-hint').text()).toContain('local Ollama runtime')
    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      contextMode: 'twin',
      twinLlmProvider: 'ollama',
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

    await wrapper.find('.model-selector-stub').trigger('click')
    await wrapper.find('#prompt').setValue('Use my twin records with the selected API model')
    await wrapper.find('#contextMode').setValue('twin')
    await wrapper.findAll('.runtime-toggle button').find(button => button.text() === 'API / OpenRouter').trigger('click')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.findAll('.runtime-toggle button').find(button => button.text() === 'API / OpenRouter').attributes('disabled')).toBeUndefined()
    expect(wrapper.find('.web-search-hint').text()).not.toContain('local Ollama runtime')
    expect(wrapper.text()).toContain('sends selected vault/twin context to OpenRouter')
    expect(wrapper.emitted('submit')[0][0]).toMatchObject({
      contextMode: 'twin',
      twinLlmProvider: 'openrouter',
      models: ['openai/gpt-4o']
    })
  })

  it('blocks Private Local twin prompts when no Ollama model is configured', async () => {
    const wrapper = mountDialog({
      twinLlmProvider: 'ollama',
      ollamaModel: ''
    })

    await wrapper.find('#prompt').setValue('Use my twin records')
    await wrapper.find('#contextMode').setValue('twin')

    expect(wrapper.text()).toContain('Select an Ollama model in Settings')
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

    await wrapper.find('.model-selector-stub').trigger('click')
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

    await wrapper.find('.model-selector-stub').trigger('click')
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

    await wrapper.find('.model-selector-stub').trigger('click')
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
      twinLlmProvider: 'ollama',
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

    await wrapper.find('.model-selector-stub').trigger('click')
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

    await wrapper.find('.model-selector-stub').trigger('click')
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

    await wrapper.find('.model-selector-stub').trigger('click')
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

    await wrapper.find('.model-selector-stub').trigger('click')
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

    await wrapper.find('.model-selector-stub').trigger('click')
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

    await wrapper.find('.model-selector-stub').trigger('click')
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
