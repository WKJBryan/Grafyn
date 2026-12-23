import { describe, expect, it, vi, beforeEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'

vi.mock('vue-router', () => ({
  useRoute: () => ({ query: {} })
}))

vi.mock('@/api/client', () => ({
  twin: {
    getReview: vi.fn().mockResolvedValue([]),
    listMemoryDigest: vi.fn().mockResolvedValue([]),
    listConstitutionItems: vi.fn().mockResolvedValue([]),
    listActionGaps: vi.fn().mockResolvedValue([]),
    listDecisionEpisodes: vi.fn().mockResolvedValue([]),
    listLearnedCases: vi.fn().mockResolvedValue([]),
    getConstitutionSetup: vi.fn().mockResolvedValue({}),
    updateDecisionOutcome: vi.fn().mockResolvedValue({})
  }
}))

import TwinReviewView from '@/views/TwinReviewView.vue'
import { twin } from '@/api/client'

function decisionItem(overrides = {}, episodeOverrides = {}) {
  return {
    episode: {
      id: 'episode-1',
      session_id: 'session-1',
      tile_id: 'tile-1',
      decision: 'Ship the importer before polish?',
      options: ['Ship now', 'Wait a sprint'],
      chosen_option: null,
      twin_prediction: null,
      agreement: null,
      correction_note: null,
      primitive_assessment: {},
      reflection_cards: [],
      ...episodeOverrides
    },
    reflection_cards: [],
    feedback_events: [],
    prediction_sealed: false,
    ...overrides
  }
}

async function mountWithDecisions(items) {
  twin.listDecisionEpisodes.mockResolvedValue(items)
  const wrapper = mount(TwinReviewView, {
    global: { plugins: [createPinia()] }
  })
  await flushPromises()
  // Full decision cards live on the Decisions tab; the overview shows compact rows.
  await wrapper.findAll('.tab-button')
    .find(button => button.text().includes('Decisions'))
    .trigger('click')
  await flushPromises()
  return wrapper
}

describe('TwinReviewView decision predictions', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.clearAllMocks()
    twin.getReview.mockResolvedValue([])
    twin.listMemoryDigest.mockResolvedValue([])
    twin.listConstitutionItems.mockResolvedValue([])
    twin.listActionGaps.mockResolvedValue([])
    twin.getConstitutionSetup.mockResolvedValue({})
    twin.updateDecisionOutcome.mockResolvedValue({})
  })

  it('shows the sealed badge and no prediction content before the outcome', async () => {
    const wrapper = await mountWithDecisions([
      decisionItem({ prediction_sealed: true })
    ])

    expect(wrapper.text()).toContain('Twin sealed a prediction')
    expect(wrapper.text()).not.toContain('Twin predicted')
    expect(wrapper.find('.prediction-reveal').exists()).toBe(false)
  })

  it('reveals the prediction with a Missed badge and correction input after a disagreeing outcome', async () => {
    const wrapper = await mountWithDecisions([
      decisionItem(
        { prediction_sealed: false },
        {
          chosen_option: 'Wait a sprint',
          agreement: false,
          twin_prediction: {
            predicted_option: 'Ship now',
            confidence: 0.8,
            rationale: 'Past launches favored speed.',
            parse_mode: 'json',
            model_id: 'test/model',
            context_version: 'ctx-test',
            sealed_at: '2026-06-12T00:00:00Z'
          }
        }
      )
    ])

    expect(wrapper.text()).toContain('Twin predicted')
    expect(wrapper.text()).toContain('Ship now')
    expect(wrapper.text()).toContain('80% confident')
    expect(wrapper.text()).toContain('Missed')
    expect(wrapper.text()).toContain('Past launches favored speed.')
    expect(wrapper.find('.correction-row input').exists()).toBe(true)
  })

  it('shows Matched badge without a correction input on agreement', async () => {
    const wrapper = await mountWithDecisions([
      decisionItem(
        { prediction_sealed: false },
        {
          chosen_option: 'Ship now',
          agreement: true,
          twin_prediction: {
            predicted_option: 'Ship now',
            confidence: 0.6,
            rationale: null,
            parse_mode: 'json',
            model_id: 'test/model',
            context_version: 'ctx-test',
            sealed_at: '2026-06-12T00:00:00Z'
          }
        }
      )
    ])

    expect(wrapper.text()).toContain('Matched my choice')
    expect(wrapper.find('.correction-row input').exists()).toBe(false)
  })

  it('sends a changed chosen_option and correction_note, not an unchanged regret score', async () => {
    const wrapper = await mountWithDecisions([
      decisionItem(
        { prediction_sealed: false },
        {
          chosen_option: 'Neither',
          regret_score: 4,
          agreement: false,
          twin_prediction: {
            predicted_option: 'Ship now',
            confidence: null,
            rationale: null,
            parse_mode: 'json',
            model_id: 'test/model',
            context_version: 'ctx-test',
            sealed_at: '2026-06-12T00:00:00Z'
          }
        }
      )
    ])

    await wrapper.find('.chosen-option-select').setValue('Wait a sprint')
    await wrapper.find('.correction-row input').setValue('Twin overweights speed.')
    await wrapper.find('.outcome-row button').trigger('click')
    await flushPromises()

    expect(twin.updateDecisionOutcome).toHaveBeenCalledWith(
      'episode-1',
      {
        choice_reason: null,
        outcome: null,
        lesson: null,
        chosen_option: 'Wait a sprint',
        correction_note: 'Twin overweights speed.'
      }
    )
  })

  it('leaves an unchanged choice out when only the regret score changed', async () => {
    const wrapper = await mountWithDecisions([
      decisionItem({}, { chosen_option: 'Ship now', regret_score: 4 })
    ])

    await wrapper.find('input[type="number"]').setValue('0')
    await wrapper.find('.save-outcome').trigger('click')
    await flushPromises()

    expect(twin.updateDecisionOutcome).toHaveBeenCalledWith('episode-1', expect.objectContaining({
      chosen_option: null,
      regret_score: 0
    }))
  })

  it('saves the typed reason of a choice and shows it again', async () => {
    const wrapper = await mountWithDecisions([decisionItem({}, { choice_reason: 'Old reason' })])

    const field = wrapper.find('input.choice-reason')
    expect(field.element.value).toBe('Old reason')
    await field.setValue(' The empty states confuse people. ')
    await wrapper.find('.save-outcome').trigger('click')
    await flushPromises()

    expect(twin.updateDecisionOutcome).toHaveBeenCalledWith('episode-1', expect.objectContaining({
      choice_reason: 'The empty states confuse people.'
    }))
  })

  it('sends an empty string only for text the user cleared', async () => {
    const wrapper = await mountWithDecisions([
      decisionItem({}, { outcome: null, lesson: 'Old lesson', agreement: false, correction_note: 'Old note' })
    ])

    await wrapper.find('input[placeholder="What it taught you"]').setValue('')
    await wrapper.find('.correction-row input').setValue('')
    await wrapper.find('.save-outcome').trigger('click')
    await flushPromises()

    expect(twin.updateDecisionOutcome).toHaveBeenCalledWith('episode-1', {
      choice_reason: null,
      outcome: null,
      lesson: '',
      chosen_option: null,
      correction_note: ''
    })
  })

  it('shows the stored values after a save and keeps text typed in other rows', async () => {
    const first = { chosen_option: 'Ship now', updated_at: '2026-06-12T00:00:00Z' }
    const second = { id: 'episode-2', updated_at: '2026-06-12T00:00:00Z' }
    const wrapper = await mountWithDecisions([decisionItem({}, first), decisionItem({}, second)])
    const [firstRow, secondRow] = wrapper.findAll('.decision-card')

    await secondRow.find('input[placeholder="What it taught you"]').setValue('Typed, not saved')
    await firstRow.find('.chosen-option-select').setValue('')
    twin.listDecisionEpisodes.mockResolvedValue([
      decisionItem({}, { ...first, updated_at: '2026-06-13T00:00:00Z' }),
      decisionItem({}, second)
    ])
    await firstRow.find('.save-outcome').trigger('click')
    await flushPromises()

    expect(firstRow.find('.chosen-option-select').element.value).toBe('Ship now')
    expect(secondRow.find('input[placeholder="What it taught you"]').element.value).toBe('Typed, not saved')
  })

  it('keeps legacy episodes without options editable via free text', async () => {
    const wrapper = await mountWithDecisions([
      decisionItem({}, { options: [], chosen_option: 'Did something else' })
    ])

    const freeText = wrapper.find('.outcome-row input[placeholder="Chosen option"]')
    expect(freeText.exists()).toBe(true)
    expect(freeText.element.value).toBe('Did something else')
  })
})
