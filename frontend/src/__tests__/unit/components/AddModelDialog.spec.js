import { describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import AddModelDialog from '@/components/canvas/AddModelDialog.vue'

const { listOllamaModels } = vi.hoisted(() => ({ listOllamaModels: vi.fn() }))
vi.mock('@/api/client', () => ({ settings: { listOllamaModels } }))

function mountDialog(props = {}) {
  return mount(AddModelDialog, {
    props: {
      models: [
        { id: 'openai/gpt-4o', name: 'GPT-4o' },
        { id: 'anthropic/claude-3.5-sonnet', name: 'Claude 3.5 Sonnet' }
      ],
      presets: [],
      existingModelIds: [],
      ...props
    },
    global: {
      stubs: {
        ModelSelector: {
          props: ['modelValue', 'models', 'presets'],
          emits: ['update:modelValue', 'create-preset'],
          template: `
            <div>
              <div class="selector-presets">{{ presets.length }}</div>
              <div class="selector-models">{{ models.length }}</div>
              <div class="selector-selection">{{ modelValue.length }}</div>
              <button class="select-model-stub" @click="$emit('update:modelValue', ['anthropic/claude-3.5-sonnet'])" />
              <button class="create-preset-stub" @click="$emit('create-preset', { name: 'Compare', modelIds: ['anthropic/claude-3.5-sonnet'] })" />
            </div>
          `
        }
      }
    }
  })
}

describe('AddModelDialog', () => {
  it('uses live installed local models and excludes responses already on the tile', async () => {
    listOllamaModels.mockResolvedValue([{ id: 'existing:8b' }, { id: 'new:8b' }])
    const wrapper = mountDialog({ runtimeProvider: 'ollama', existingModelIds: ['existing:8b'] })
    await flushPromises()
    expect(wrapper.findAll('input[type="checkbox"]')).toHaveLength(1)
    expect(wrapper.find('.runtime-model-list').text()).toContain('new:8b')
    expect(wrapper.find('.runtime-options').exists()).toBe(false)
    await wrapper.get('input[type="checkbox"]').setValue(true)
    await wrapper.get('.btn-primary').trigger('click')
    expect(wrapper.emitted('submit')).toEqual([[['new:8b']]])
    wrapper.unmount()
  })

  it('keeps local submission blocked when Ollama fails, without claiming no models exist', async () => {
    listOllamaModels.mockRejectedValue(new Error('disconnected'))
    const wrapper = mountDialog({ runtimeProvider: 'ollama' })
    await flushPromises()
    expect(wrapper.text()).toContain('Ollama unavailable: disconnected')
    expect(wrapper.text()).not.toContain('No additional models are available')
    expect(wrapper.get('.btn-primary').attributes('disabled')).toBeDefined()
    wrapper.unmount()
  })
  it('passes presets into the selector and starts blank while excluding existing models', () => {
    const wrapper = mountDialog({
      presets: [{ id: 'preset-1', name: 'Compare', model_ids: ['anthropic/claude-3.5-sonnet'] }],
      existingModelIds: ['openai/gpt-4o']
    })

    expect(wrapper.find('.selector-presets').text()).toBe('1')
    expect(wrapper.find('.selector-models').text()).toBe('1')
    expect(wrapper.find('.selector-selection').text()).toBe('0')
  })

  it('forwards preset events and submits selected models', async () => {
    const wrapper = mountDialog()

    await wrapper.find('.create-preset-stub').trigger('click')
    await wrapper.find('.select-model-stub').trigger('click')
    await wrapper.find('.btn-primary').trigger('click')

    expect(wrapper.emitted('create-preset')).toEqual([
      [{ name: 'Compare', modelIds: ['anthropic/claude-3.5-sonnet'] }]
    ])
    expect(wrapper.emitted('submit')).toEqual([
      [['anthropic/claude-3.5-sonnet']]
    ])
  })

  it('shows an empty state when no additional models are available', () => {
    const wrapper = mountDialog({
      existingModelIds: ['openai/gpt-4o', 'anthropic/claude-3.5-sonnet']
    })

    expect(wrapper.text()).toContain('No additional models are available')
    expect(wrapper.find('.selector-models').exists()).toBe(false)
    expect(wrapper.find('.btn-primary').attributes('disabled')).toBeDefined()
  })
})
