import { describe, expect, it, vi } from 'vitest'
import { mount } from '@vue/test-utils'
import DebateNode from '@/components/canvas/DebateNode.vue'

function mountNode(debate = {}) {
  return mount(DebateNode, {
    props: {
      debate: {
        id: 'debate-1',
        debate_mode: 'standard',
        status: 'active',
        participating_models: ['openai/gpt-4o'],
        rounds: [],
        position: { x: 0, y: 0, width: 320, height: 240 },
        ...debate
      }
    },
    global: {
      stubs: {
        GIcon: { template: '<span />' }
      }
    }
  })
}

describe('DebateNode', () => {
  it('shows a prose recap instead of chopping the last round', () => {
    const wrapper = mountNode({
      recap: 'Nobody is signing tonight. The leftover fight is rent versus moving.',
      rounds: [{
        round_number: 1,
        topic: 'Topic',
        created_at: new Date().toISOString(),
        responses: [{
          model_id: 'openai/gpt-4o',
          model_name: 'GPT-4o',
          content: 'This long last-round speech should not be the preview.',
          stance: null,
          cost_usd: null
        }]
      }]
    })

    expect(wrapper.text()).toContain('Nobody is signing tonight.')
    expect(wrapper.text()).not.toContain('This long last-round speech should not be the preview.')
  })

  it('says so when the last round has no recap', () => {
    const round = { round_number: 1, topic: 'Topic', created_at: '2026-01-01T10:00:00Z', responses: [] }
    const showsNotice = debate =>
      mountNode({ format: 'turns', status: 'completed', rounds: [round], ...debate })
        .text().includes('did not finish a summary')

    expect(showsNotice({ recap: null, recap_updated_at: null })).toBe(true)
    expect(showsNotice({ recap: 'Old.', recap_updated_at: '2026-01-01T09:00:00Z' })).toBe(true)
    expect(showsNotice({ recap: 'New.', recap_updated_at: '2026-01-01T10:01:00Z' })).toBe(false)
    expect(showsNotice({ recap: null, status: 'active' })).toBe(false)
    expect(showsNotice({ recap: null, format: '' })).toBe(false)
  })

  it('emits reply when the recap is ready', async () => {
    const wrapper = mountNode({
      status: 'completed',
      recap: 'The room wants an email, not another round.'
    })
    await wrapper.find('.reply-btn').trigger('click')
    expect(wrapper.emitted('reply')[0]).toEqual(['debate-1'])
  })

  it('shows each completed debate response cost in the expanded view', () => {
    const wrapper = mount(DebateNode, {
      props: {
        isExpanded: true,
        debate: {
          id: 'debate-1',
          debate_mode: 'standard',
          status: 'completed',
          participating_models: ['openai/gpt-4o'],
          position: { x: 0, y: 0, width: 320, height: 240 },
          rounds: [{
            round_number: 1,
            topic: 'Topic',
            created_at: new Date().toISOString(),
            responses: [{
              model_id: 'openai/gpt-4o',
              model_name: 'GPT-4o',
              content: 'Response',
              stance: null,
              cost_usd: 0.00003
            }]
          }]
        }
      },
      global: { stubs: { GIcon: { template: '<span />' } } }
    })

    expect(wrapper.find('.response-cost').text()).toBe('< $0.0001')
  })

  const stances = [
    { model_id: 'openai/gpt-4o', model_name: 'gpt-4o', stance: 'Move, with a remote fallback', opening_stance: 'Move now', status: 'active' },
    { model_id: 'anthropic/claude', model_name: 'claude', stance: 'Stay', opening_stance: 'Stay', status: 'conceded' }
  ]
  const finishedRound = {
    round_number: 1,
    topic: 'Round 1',
    created_at: new Date().toISOString(),
    moderator: { crux: 'Whether savings beat growth', question: 'claude, what does staying buy?' },
    responses: [{
      model_id: 'anthropic/claude',
      model_name: 'claude',
      content: 'You said "growth compounds". Fair.',
      stance: 'Stay',
      position: 'conceded'
    }]
  }

  it('shows the question, each side, and the crux of a moderated debate', () => {
    const wrapper = mountNode({
      format: 'turns',
      status: 'completed',
      stop_reason: 'concession',
      question: 'Should Ana move to Berlin?',
      crux: 'Whether savings beat growth',
      participating_models: ['openai/gpt-4o', 'anthropic/claude'],
      stances,
      rounds: [finishedRound]
    })

    const text = wrapper.text()
    expect(text).toContain('Should Ana move to Berlin?')
    expect(text).toContain('Move, with a remote fallback')
    expect(text).toContain('moved')
    expect(text).toContain('conceded')
    expect(text).toContain('Whether savings beat growth')
    expect(text).toContain('One side was left standing')
    expect(wrapper.find('.mode-badge').text()).toBe('moderated')
  })

  it('does not blame the models for a debate that was cut off', () => {
    const wrapper = mountNode({ format: 'turns', status: 'completed', stop_reason: 'error', stances, rounds: [finishedRound] })

    expect(wrapper.text()).toContain('Stopped before it finished')
  })

  it('shows moderator notes and stances in the expanded fight', () => {
    const wrapper = mount(DebateNode, {
      props: {
        isExpanded: true,
        debate: {
          id: 'debate-1',
          format: 'turns',
          status: 'completed',
          participating_models: ['openai/gpt-4o', 'anthropic/claude'],
          position: { x: 0, y: 0, width: 320, height: 240 },
          stances,
          rounds: [finishedRound]
        }
      },
      global: { stubs: { GIcon: { template: '<span />' } } }
    })
    const note = wrapper.find('.moderator-note').text()
    expect(note).toContain('Whether savings beat growth')
    expect(note).toContain('claude, what does staying buy?')
    expect(wrapper.find('.response-stance').text()).toBe('Stay')
  })

  it('lets the user pick the side that convinced them', async () => {
    const wrapper = mountNode({
      format: 'turns',
      status: 'completed',
      participating_models: ['openai/gpt-4o', 'anthropic/claude'],
      stances,
      rounds: [finishedRound]
    })
    const options = wrapper.findAll('.verdict-option')
    expect(options.map(o => o.text())).toEqual(['gpt-4o', 'claude', 'Neither'])

    await options[0].trigger('click')
    await wrapper.find('.verdict-rationale').setValue('  Growth compounds  ')
    await wrapper.find('.verdict-submit').trigger('click')

    expect(wrapper.emitted('verdict')[0]).toEqual(['debate-1', 'openai/gpt-4o', 'Growth compounds'])
  })

  it('records "neither" as no winner', async () => {
    const wrapper = mountNode({ status: 'completed', stances, rounds: [finishedRound] })
    const options = wrapper.findAll('.verdict-option')
    await options[options.length - 1].trigger('click')
    await wrapper.find('.verdict-submit').trigger('click')
    expect(wrapper.emitted('verdict')[0]).toEqual(['debate-1', null, ''])
  })

  it('shows the saved verdict instead of the picker', () => {
    const wrapper = mountNode({
      status: 'completed',
      stances,
      rounds: [finishedRound],
      verdict: { winner_model_id: 'anthropic/claude', winner_stance: 'Stay', recorded_at: new Date().toISOString() }
    })
    expect(wrapper.find('.verdict-picker').exists()).toBe(false)
    expect(wrapper.find('.verdict-done').text()).toContain('You sided with claude: Stay')
  })

  it('names who has the floor and hides the POSITION line while streaming', () => {
    const wrapper = mount(DebateNode, {
      props: {
        isExpanded: true,
        debate: {
          id: 'debate-1',
          format: 'turns',
          status: 'active',
          participating_models: ['openai/gpt-4o', 'anthropic/claude'],
          position: { x: 0, y: 0, width: 320, height: 240 },
          stances,
          rounds: []
        },
        streamingContent: {
          currentRound: 1,
          speaking: 'openai/gpt-4o',
          moderating: false,
          completedRounds: [],
          models: { 'openai/gpt-4o': 'You said "stay". No.\nPOSITION: held' }
        }
      },
      global: { stubs: { GIcon: { template: '<span />' } } }
    })
    expect(wrapper.find('.live-status').text()).toBe('gpt-4o has the floor')
    expect(wrapper.find('.round-card.streaming').text()).not.toContain('POSITION')
    expect(wrapper.find('.verdict-picker').exists()).toBe(false)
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
