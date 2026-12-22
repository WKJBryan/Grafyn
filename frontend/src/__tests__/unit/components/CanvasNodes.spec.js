import { mount, RouterLinkStub } from '@vue/test-utils'
import { nextTick } from 'vue'
import { afterEach, describe, expect, it } from 'vitest'
import PromptNode from '@/components/canvas/PromptNode.vue'
import LLMNode from '@/components/canvas/LLMNode.vue'
import DebateNode from '@/components/canvas/DebateNode.vue'

const mountedWrappers = []

function mountAttached(component, options) {
  const wrapper = mount(component, {
    attachTo: document.body,
    ...options,
    global: { stubs: { RouterLink: RouterLinkStub }, ...options.global }
  })
  mountedWrappers.push(wrapper)
  return wrapper
}

function mouse(target, type, coords = {}) {
  target.dispatchEvent(new MouseEvent(type, {
    bubbles: true,
    ...coords
  }))
}

afterEach(() => {
  while (mountedWrappers.length > 0) {
    mountedWrappers.pop().unmount()
  }
})

describe('Canvas Nodes', () => {
  it('renders full completed LLM response content without truncation', () => {
    const content = 'a'.repeat(3501)
    const wrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        response: {
          status: 'completed',
          content,
          model_name: 'GPT-4',
          position: { x: 10, y: 20, width: 280, height: 200 }
        },
        isStreaming: false,
        selected: false,
        availableModels: []
      }
    })

    expect(wrapper.find('.response-text').text()).toBe(content)
    expect(wrapper.html()).not.toContain('Content truncated')
  })

  it('renders resize handles for prompt, response, and debate nodes', () => {
    const promptWrapper = mountAttached(PromptNode, {
      props: {
        tile: {
          id: 'prompt-1',
          prompt: 'Prompt',
          responses: { 'openai/gpt-4': { status: 'completed' } },
          created_at: new Date().toISOString(),
          position: { x: 0, y: 0, width: 200, height: 120 }
        }
      }
    })
    const llmWrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        response: {
          status: 'completed',
          content: 'Response',
          model_name: 'GPT-4',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        availableModels: []
      }
    })
    const debateWrapper = mountAttached(DebateNode, {
      props: {
        debate: {
          id: 'debate-1',
          participating_models: ['openai/gpt-4'],
          rounds: [],
          status: 'active',
          position: { x: 0, y: 0, width: 280, height: 200 },
          debate_mode: 'auto'
        }
      }
    })

    expect(promptWrapper.find('.resize-handle').exists()).toBe(true)
    expect(llmWrapper.find('.resize-handle').exists()).toBe(true)
    expect(debateWrapper.find('.resize-handle').exists()).toBe(true)
  })

  it('keeps prompt tile text selectable instead of starting a move drag', () => {
    const wrapper = mountAttached(PromptNode, {
      props: {
        tile: {
          id: 'prompt-1',
          prompt: 'Copy this prompt text from the canvas tile.',
          responses: { 'openai/gpt-4': { status: 'completed' } },
          created_at: new Date().toISOString(),
          position: { x: 15, y: 25, width: 200, height: 120 }
        }
      }
    })

    const content = wrapper.find('.node-content')
    expect(content.attributes('data-selectable-text')).toBe('true')

    mouse(wrapper.find('.prompt-text').element, 'mousedown', { clientX: 10, clientY: 10, button: 0 })
    mouse(document, 'mousemove', { clientX: 60, clientY: 40, button: 0 })
    mouse(document, 'mouseup', { clientX: 60, clientY: 40, button: 0 })

    expect(wrapper.emitted('drag')).toBeUndefined()
  })

  it('marks response tile body text as selectable', () => {
    const wrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        response: {
          status: 'completed',
          content: 'Copy this response from the canvas tile.',
          model_name: 'GPT-4',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        availableModels: []
      }
    })

    expect(wrapper.find('.node-content').attributes('data-selectable-text')).toBe('true')
  })

  it('resizes prompt nodes and keeps x/y fixed when dragging from the resize handle', () => {
    const wrapper = mountAttached(PromptNode, {
      props: {
        tile: {
          id: 'prompt-1',
          prompt: 'Prompt',
          responses: { 'openai/gpt-4': { status: 'completed' } },
          created_at: new Date().toISOString(),
          position: { x: 15, y: 25, width: 200, height: 120 }
        }
      }
    })

    mouse(wrapper.find('.resize-handle').element, 'mousedown', { clientX: 0, clientY: 0, button: 0 })
    mouse(document, 'mousemove', { clientX: 60, clientY: 40, button: 0 })
    mouse(document, 'mouseup', { clientX: 60, clientY: 40, button: 0 })

    const [[tileId, position]] = wrapper.emitted('drag')
    expect(tileId).toBe('prompt-1')
    expect(position).toEqual({ x: 15, y: 25, width: 260, height: 160 })
  })

  const position = { x: 10, y: 20, width: 400, height: 300 }
  it.each([
    ['prompt', PromptNode, { tile: { id: 'prompt-1', prompt: 'Prompt', responses: {}, position } }],
    ['response', LLMNode, { tileId: 'tile-1', modelId: 'm', response: { status: 'completed', content: '', position } }],
    ['debate', DebateNode, { debate: { id: 'debate-1', status: 'completed', participating_models: [], rounds: [], position } }]
  ])('a %s node follows the mouse at any zoom', (_kind, component, props) => {
    const wrapper = mountAttached(component, { props, global: { provide: { canvasZoom: () => 0.5 } } })
    const lastPosition = () => wrapper.emitted('drag').at(-1).at(-1)

    mouse(wrapper.find('.node-header').element, 'mousedown', { clientX: 0, clientY: 0, button: 0 })
    mouse(document, 'mousemove', { clientX: 50, clientY: 25 })
    expect(lastPosition()).toEqual({ x: 110, y: 70, width: 400, height: 300 })
    mouse(document, 'mouseup')
    expect(document.body.classList.contains('tile-dragging')).toBe(false)

    mouse(wrapper.find('.resize-handle').element, 'mousedown', { clientX: 0, clientY: 0, button: 0 })
    mouse(document, 'mousemove', { clientX: 50, clientY: 25 })
    expect(lastPosition()).toEqual({ x: 10, y: 20, width: 500, height: 350 })
    mouse(document, 'mouseup')

    const count = wrapper.emitted('drag').length
    mouse(document, 'mousemove', { clientX: 90, clientY: 90 })
    expect(wrapper.emitted('drag')).toHaveLength(count)
  })

  it('emits show-add-model-dialog when the prompt tile add-model button is clicked', async () => {
    const wrapper = mountAttached(PromptNode, {
      props: {
        tile: {
          id: 'prompt-1',
          prompt: 'Prompt',
          responses: {
            'openai/gpt-4': { status: 'completed' }
          },
          created_at: new Date().toISOString(),
          position: { x: 15, y: 25, width: 200, height: 120 }
        }
      }
    })

    await wrapper.find('.add-model-btn').trigger('pointerdown')
    await wrapper.find('.add-model-btn').trigger('mousedown')
    await wrapper.find('.add-model-btn').trigger('click')

    expect(wrapper.emitted('show-add-model-dialog')).toEqual([[{ tileId: 'prompt-1' }]])
  })

  it('labels decision prompt tiles', () => {
    const wrapper = mountAttached(PromptNode, {
      props: {
        tile: {
          id: 'decision-1',
          prompt_type: 'decision',
          prompt: 'Should we build Decision Mirror?',
          decision_metadata: { review_date: '2026-05-15' },
          responses: { 'openai/gpt-4': { status: 'completed' } },
          created_at: new Date().toISOString(),
          position: { x: 15, y: 25, width: 200, height: 120 }
        }
      }
    })

    expect(wrapper.find('.decision-badge').text()).toBe('Decision')
    expect(wrapper.text()).toContain('2026-05-15')
  })

  it('shows root lineage separately from prompt context mode', () => {
    const wrapper = mountAttached(PromptNode, {
      props: {
        tile: {
          id: 'prompt-root',
          prompt: 'Root decision prompt',
          context_mode: 'twin',
          responses: { 'openai/gpt-4': { status: 'completed' } },
          created_at: new Date().toISOString(),
          position: { x: 15, y: 25, width: 220, height: 120 }
        }
      }
    })

    expect(wrapper.find('.lineage-badge').text()).toBe('Root')
    expect(wrapper.find('.context-mode-badge').text()).toBe('Context: Twin')
  })

  it('shows branch lineage with parent ids independently from context mode', () => {
    const wrapper = mountAttached(PromptNode, {
      props: {
        tile: {
          id: 'prompt-branch',
          prompt: 'Branch prompt',
          parent_tile_id: 'parent-tile',
          parent_model_id: 'openai/gpt-4',
          context_mode: 'full_history',
          responses: { 'openai/gpt-4': { status: 'completed' } },
          created_at: new Date().toISOString(),
          position: { x: 15, y: 25, width: 220, height: 120 }
        }
      }
    })

    expect(wrapper.find('.lineage-badge').text()).toBe('Branch')
    expect(wrapper.find('.lineage-badge').attributes('title')).toContain('parent-tile')
    expect(wrapper.find('.lineage-badge').attributes('title')).toContain('openai/gpt-4')
    expect(wrapper.find('.context-mode-badge').text()).toBe('Context: Full History')
  })

  it('enforces minimum size when resizing prompt nodes', () => {
    const wrapper = mountAttached(PromptNode, {
      props: {
        tile: {
          id: 'prompt-1',
          prompt: 'Prompt',
          responses: { 'openai/gpt-4': { status: 'completed' } },
          created_at: new Date().toISOString(),
          position: { x: 15, y: 25, width: 200, height: 120 }
        }
      }
    })

    mouse(wrapper.find('.resize-handle').element, 'mousedown', { clientX: 100, clientY: 100, button: 0 })
    mouse(document, 'mousemove', { clientX: -200, clientY: -200, button: 0 })
    mouse(document, 'mouseup', { clientX: -200, clientY: -200, button: 0 })

    const [[, position]] = wrapper.emitted('drag')
    expect(position.width).toBe(200)
    expect(position.height).toBe(120)
  })

  it('resizes LLM response nodes without starting a move drag', () => {
    const wrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        response: {
          status: 'completed',
          content: 'Response',
          model_name: 'GPT-4',
          position: { x: 5, y: 6, width: 280, height: 200 }
        },
        availableModels: []
      }
    })

    mouse(wrapper.find('.resize-handle').element, 'mousedown', { clientX: 10, clientY: 10, button: 0 })
    mouse(document, 'mousemove', { clientX: 50, clientY: 70, button: 0 })
    mouse(document, 'mouseup', { clientX: 50, clientY: 70, button: 0 })

    const [[tileId, modelId, position]] = wrapper.emitted('drag')
    expect(tileId).toBe('tile-1')
    expect(modelId).toBe('openai/gpt-4')
    expect(position).toEqual({ x: 5, y: 6, width: 320, height: 260 })
  })

  it('enforces minimum size when resizing debate nodes', () => {
    const wrapper = mountAttached(DebateNode, {
      props: {
        debate: {
          id: 'debate-1',
          participating_models: ['openai/gpt-4'],
          rounds: [],
          status: 'active',
          position: { x: 30, y: 40, width: 280, height: 200 },
          debate_mode: 'auto'
        }
      }
    })

    mouse(wrapper.find('.resize-handle').element, 'mousedown', { clientX: 100, clientY: 100, button: 0 })
    mouse(document, 'mousemove', { clientX: -400, clientY: -400, button: 0 })
    mouse(document, 'mouseup', { clientX: -400, clientY: -400, button: 0 })

    const [[debateId, position]] = wrapper.emitted('drag')
    expect(debateId).toBe('debate-1')
    expect(position).toEqual({ x: 30, y: 40, width: 280, height: 200 })
  })

  it('collects a prompt before emitting continue on a debate node', async () => {
    const wrapper = mountAttached(DebateNode, {
      props: {
        debate: {
          id: 'debate-1',
          participating_models: ['openai/gpt-4'],
          rounds: [],
          status: 'active',
          position: { x: 0, y: 0, width: 280, height: 200 },
          debate_mode: 'auto'
        }
      }
    })

    // Clicking Continue opens a prompt-collection affordance instead of emitting immediately
    await wrapper.find('.continue-btn').trigger('click')
    await nextTick()
    expect(wrapper.emitted('continue')).toBeUndefined()
    expect(wrapper.find('.continue-overlay').exists()).toBe(true)

    await wrapper.find('.continue-prompt-input').setValue('Push back on the pricing argument')
    await wrapper.find('.continue-prompt-submit').trigger('click')

    expect(wrapper.emitted('continue')).toEqual([['debate-1', 'Push back on the pricing argument']])
  })

  it('does not emit continue for a blank debate prompt', async () => {
    const wrapper = mountAttached(DebateNode, {
      props: {
        debate: {
          id: 'debate-1',
          participating_models: ['openai/gpt-4'],
          rounds: [],
          status: 'active',
          position: { x: 0, y: 0, width: 280, height: 200 },
          debate_mode: 'auto'
        }
      }
    })

    await wrapper.find('.continue-btn').trigger('click')
    await nextTick()
    await wrapper.find('.continue-prompt-submit').trigger('click')

    expect(wrapper.emitted('continue')).toBeUndefined()
  })

  it('shows every selected branch model chip instead of collapsing after three', async () => {
    const availableModels = [
      { id: 'openai/gpt-4', name: 'OpenAI: GPT-4' },
      { id: 'anthropic/claude-3.5-sonnet', name: 'Anthropic: Claude 3.5 Sonnet' },
      { id: 'google/gemini-1.5-pro', name: 'Google: Gemini 1.5 Pro' },
      { id: 'meta-llama/llama-3.1-70b-instruct', name: 'Meta: Llama 3.1 70B Instruct' },
      { id: 'mistral/large', name: 'Mistral: Large' }
    ]
    const wrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        response: {
          status: 'completed',
          content: 'Response',
          model_name: 'GPT-4',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        availableModels
      }
    })

    await wrapper.find('.branch-btn').trigger('click')
    await nextTick()
    await wrapper.find('.models-toggle').trigger('click')
    await nextTick()

    const checkboxes = wrapper.findAll('.model-picker-item input[type="checkbox"]')
    for (const checkbox of checkboxes.slice(1)) {
      await checkbox.setValue(true)
    }
    await nextTick()

    expect(wrapper.findAll('.branch-model-tag')).toHaveLength(5)
    expect(wrapper.find('.branch-model-tags').text()).toContain('GPT-4')
    expect(wrapper.find('.branch-model-tags').text()).toContain('Claude 3.5 Sonnet')
    expect(wrapper.find('.branch-model-tags').text()).toContain('Gemini 1.5 Pro')
    expect(wrapper.find('.more-models').exists()).toBe(false)
  })

  it('shows Think Harder only for completed responses', () => {
    const completedWrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        response: {
          status: 'completed',
          content: 'Response',
          model_name: 'GPT-4',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        isStreaming: false,
        availableModels: []
      }
    })
    const streamingWrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-2',
        modelId: 'openai/gpt-4',
        response: {
          status: 'streaming',
          content: 'Partial',
          model_name: 'GPT-4',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        isStreaming: true,
        availableModels: []
      }
    })
    const errorWrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-3',
        modelId: 'openai/gpt-4',
        response: {
          status: 'error',
          content: '',
          model_name: 'GPT-4',
          error: 'Oops',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        isStreaming: false,
        availableModels: []
      }
    })

    expect(completedWrapper.find('.think-harder-btn').exists()).toBe(true)
    expect(streamingWrapper.find('.think-harder-btn').exists()).toBe(false)
    expect(errorWrapper.find('.think-harder-btn').exists()).toBe(false)
  })

  it('renders backend-provided empty-response errors in the node body', () => {
    const wrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        response: {
          status: 'error',
          content: '',
          model_name: 'GPT-4',
          error: 'No response returned from model',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        isStreaming: false,
        availableModels: []
      }
    })

    expect(wrapper.find('.error-message').exists()).toBe(true)
    expect(wrapper.find('.error-message').text()).toContain('No response returned from model')
    expect(wrapper.find('.complete-indicator').exists()).toBe(false)
  })

  it('shows a web-search badge on response nodes when live web search was used', () => {
    const wrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        webSearch: true,
        response: {
          status: 'completed',
          content: 'Response',
          model_name: 'GPT-4',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        isStreaming: false,
        availableModels: []
      }
    })

    const badge = wrapper.find('.header-right .web-search-badge')
    expect(badge.exists()).toBe(true)
    expect(badge.text()).toContain('Web')
    expect(badge.attributes('title')).toBe('Live web search used for this prompt')
    expect(wrapper.find('.complete-indicator').exists()).toBe(true)
  })

  it('renders decision reflection feedback buttons and emits one-click feedback', async () => {
    const wrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        promptType: 'decision',
        decisionEpisodeId: 'decision-1',
        response: {
          status: 'completed',
          content: '## Decision Frame\nBuild Decision Mirror first.',
          model_name: 'GPT-4',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        isStreaming: false,
        availableModels: []
      }
    })

    expect(wrapper.find('.reflection-badge').text()).toBe('Reflection')
    expect(wrapper.find('.decision-feedback-bar').exists()).toBe(true)
    expect(wrapper.findComponent(RouterLinkStub).props('to')).toEqual({
      path: '/twin',
      query: { decision: 'decision-1', trace: 1 }
    })

    await wrapper.findAll('.decision-feedback-bar button').find(button => button.text() === 'Useful').trigger('click')

    expect(wrapper.emitted('decision-feedback')).toEqual([[{
      tileId: 'tile-1',
      modelId: 'openai/gpt-4',
      action: 'useful'
    }]])
  })

  it('does not show a web-search badge for note-only response nodes', () => {
    const wrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        webSearch: false,
        response: {
          status: 'completed',
          content: 'Response',
          model_name: 'GPT-4',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        isStreaming: false,
        availableModels: []
      }
    })

    expect(wrapper.find('.header-right .web-search-badge').exists()).toBe(false)
  })

  it('opens Think Harder with web search enabled and fixed model display', async () => {
    const wrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        response: {
          status: 'completed',
          content: 'Response',
          model_name: 'GPT-4',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        availableModels: [
          { id: 'openai/gpt-4', name: 'OpenAI: GPT-4' },
          { id: 'anthropic/claude-3.5-sonnet', name: 'Anthropic: Claude 3.5 Sonnet' }
        ]
      }
    })

    await wrapper.find('.think-harder-btn').trigger('click')
    await nextTick()

    expect(wrapper.find('.think-harder-overlay').exists()).toBe(true)
    expect(wrapper.find('.think-harder-model').text()).toBe('GPT-4')
    expect(wrapper.find('.think-harder-checkbox input').element.checked).toBe(true)
    expect(wrapper.find('.models-toggle').exists()).toBe(false)
  })

  it('emits think-harder payload with the selected web search setting', async () => {
    const wrapper = mountAttached(LLMNode, {
      props: {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        response: {
          status: 'completed',
          content: 'Response',
          model_name: 'GPT-4',
          position: { x: 0, y: 0, width: 280, height: 200 }
        },
        availableModels: []
      }
    })

    await wrapper.find('.think-harder-btn').trigger('click')
    await nextTick()
    await wrapper.find('.think-harder-checkbox input').setValue(false)
    await wrapper.find('.think-harder-submit').trigger('click')

    expect(wrapper.emitted('think-harder')).toEqual([[
      {
        tileId: 'tile-1',
        modelId: 'openai/gpt-4',
        webSearch: false
      }
    ]])
  })
})
