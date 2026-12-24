import { describe, expect, it, beforeEach, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import TwinReviewView from '@/views/TwinReviewView.vue'

const api = vi.hoisted(() => ({
  getReview: vi.fn(),
  resolveEvidence: vi.fn(),
  setPromotion: vi.fn(),
  changeStatement: vi.fn(),
  listMemoryDigest: vi.fn(),
  reviewMemoryDigestItem: vi.fn(),
  listConstitutionItems: vi.fn(),
  reviewConstitutionItem: vi.fn(),
  listActionGaps: vi.fn(),
  reviewActionGap: vi.fn(),
  listDecisionEpisodes: vi.fn(),
  listLearnedCases: vi.fn(),
  reviewLearnedCase: vi.fn(),
  updateDecisionOutcome: vi.fn(),
  getConstitutionSetup: vi.fn(),
  saveConstitutionSetup: vi.fn(),
  runConstitutionInference: vi.fn(),
  exportData: vi.fn()
}))
const routeState = vi.hoisted(() => ({ query: {} }))

vi.mock('vue-router', () => ({
  useRoute: () => routeState
}))

vi.mock('@/api/client', () => ({
  twin: api
}))

function mountView() {
  return mount(TwinReviewView, {
    global: {
      plugins: [createPinia()],
      stubs: {
        RouterLink: {
          props: ['to'],
          template: '<a><slot /></a>'
        }
      }
    }
  })
}

describe('TwinReviewView', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.clearAllMocks()
    routeState.query = {}
    localStorage.clear()
    api.getReview.mockResolvedValue([
      {
        record: {
          id: 'record-1',
          kind: 'preference',
          content: 'Prefers evidence-backed implementation detail.',
          confidence: 0.8,
          origin: 'inferred',
          promotion_state: 'candidate',
          metadata: { signal_family: 'explicit_feedback' }
        },
        evidence_count: 2,
        latest_evidence: { summary: 'accept feedback recorded' }
      }
    ])
    api.listMemoryDigest.mockResolvedValue([
      {
        id: 'digest-1',
        pattern: 'User benefits from hard go/no-go gates before scaling.',
        evidence_count: 3,
        confidence: 0.82,
        state: 'pending',
        trigger_reason: '3+ evidence points'
      }
    ])
    api.listConstitutionItems.mockResolvedValue([
      {
        id: 'constitution-1',
        claim: 'Validate single-user value before topology.',
        dimension: 'values',
        confidence: 0.86,
        priority: 0.9,
        status: 'candidate',
        source: 'behavior_inference',
        evidence_refs: [{
          event_id: 'evt-1',
          source_type: 'behavior',
          source_label: 'Prompt submitted'
        }],
        scope: ['research']
      }
    ])
    api.listActionGaps.mockResolvedValue([
      {
        id: 'gap-1',
        stated_value: 'Validate first',
        revealed_behavior: 'Jumps to topology',
        driver_hypothesis: 'Architecture novelty pull',
        somatic_taste_signal: 'Excitement',
        decision_risk: 'May overbuild before proof',
        confidence: 0.7,
        status: 'candidate',
        evidence_refs: [{ event_id: 'evt-2' }]
      }
    ])
    api.listLearnedCases.mockResolvedValue([])
    api.listDecisionEpisodes.mockResolvedValue([
      {
        episode: {
          id: 'decision-1',
          decision: 'Build the Twin Constitution?',
          options: ['yes', 'later'],
          review_date: '2026-05-15',
          primitive_assessment: {
            stakes: 'high',
            action_gap_risk: 'medium'
          }
        },
        reflection_cards: [
          {
            id: 'card-1',
            content: '## Decision Frame\nBuild the workspace first.',
            scores: {
              breadth_score: 0.8,
              depth_score: 0.7,
              evidence_grounding_score: 0.9,
              blind_spot_score: 0.75,
              actionability_score: 0.8,
              counterargument_score: 0.7,
              uncertainty_score: 0.65,
              privacy_score: 1,
              unsupported_claim_count: 1,
              overall_score: 0.82
            },
            evidence_packet: {
              selected_sources: [
                {
                  source_type: 'constitution_item',
                  id: 'constitution-1',
                  label: 'Validate single-user value before topology.',
                  weight: 1.35,
                  reason: 'Selected because the decision is about product sequencing.'
                },
                {
                  source_type: 'action_gap',
                  id: 'gap-1',
                  label: 'May overbuild before proof',
                  weight: 1.25,
                  reason: 'Selected as a follow-through risk.'
                }
              ],
              excluded_private_count: 1,
              excluded_rejected_count: 2,
              excluded_no_train_count: 1,
              config_snapshot: {
                preset: 'evidence_strict',
                advanced_enabled: false,
                weights: { constitution_weight: 1.35 }
              }
            }
          }
        ],
        feedback_events: [
          {
            id: 'feedback-1',
            event_type: 'feedback_recorded',
            created_at: '2026-05-08T00:00:00Z',
            payload: {
              feedback_type: 'reject',
              rationale: 'Decision Mirror reflection marked Not Me'
            }
          }
        ]
      }
    ])
    api.getConstitutionSetup.mockResolvedValue({
      twin_name: 'Alex Chen',
      twin_role: 'founder deciding from product evidence',
      source_boundaries: ['reviewed notes only'],
      values: ['evidence-backed work'],
      tastes: ['clean UX'],
      constraints: [],
      somatic_cues: [],
      action_tendencies: []
    })
    api.runConstitutionInference.mockResolvedValue({
      created_constitution_items: 1,
      created_action_gaps: 1,
      scanned_behavior_events: 6,
      scanned_notes: 3,
      scanned_interviews: 1,
      auto_active_items: 1,
      review_candidate_items: 2,
      extracted_research_findings: 1,
      pruned_stale_constitution_items: 3,
      pruned_stale_records: 2,
      skipped_domain_claims: 4
    })
    api.resolveEvidence.mockResolvedValue([
      {
        event_id: 'evt-1',
        event_type: 'feedback_recorded',
        created_at: '2026-05-06T00:00:00Z',
        session_id: 'session-1',
        model_id: 'openai/gpt-4o',
        prompt_excerpt: 'Implement this with tests.',
        response_excerpt: 'Changed src/file.rs and ran cargo test.',
        excerpt: 'raw payload text'
      }
    ])
    api.setPromotion.mockResolvedValue({})
    api.changeStatement.mockResolvedValue(1)
    api.reviewConstitutionItem.mockResolvedValue({})
    api.reviewActionGap.mockResolvedValue({})
    api.reviewMemoryDigestItem.mockResolvedValue({})
    api.updateDecisionOutcome.mockResolvedValue({})
    api.saveConstitutionSetup.mockResolvedValue({})
    api.exportData.mockResolvedValue({
      decision_mirror_benchmark: { count: 1 }
    })
  })

  it('loads the Twin Workspace overview with constitution, gaps, and decisions', async () => {
    const wrapper = mountView()
    await flushPromises()

    expect(api.listConstitutionItems).toHaveBeenCalled()
    expect(api.listActionGaps).toHaveBeenCalled()
    expect(api.listDecisionEpisodes).toHaveBeenCalled()
    expect(wrapper.text()).toContain('Twin Workspace')
    expect(wrapper.text()).toContain('Build the Twin Constitution?')
    expect(wrapper.text()).toContain('May overbuild before proof')
  })

  it('shows context trace details for a decision reflection card', async () => {
    routeState.query = { decision: 'decision-1', trace: '1' }
    const wrapper = mountView()
    await flushPromises()

    const trace = wrapper.find('.context-trace-details')
    expect(trace.exists()).toBe(true)
    expect(trace.attributes('open')).toBeDefined()
    expect(wrapper.text()).toContain('Context Trace')
    expect(wrapper.text()).toContain('Validate single-user value before topology.')
    expect(wrapper.text()).toContain('Excluded 4')
    // The mocked card is an old one: it still holds scores, weights and a config.
    for (const gone of ['Preset', 'Unsupported', 'Overall', '1.35']) {
      expect(trace.text()).not.toContain(gone)
    }
    expect(wrapper.text()).toContain('Decision Mirror reflection marked Not Me')
  })

  it('reviews constitution items from the Constitution tab', async () => {
    const wrapper = mountView()
    await flushPromises()

    await wrapper.findAll('.tab-button').find(button => button.text().includes('Constitution')).trigger('click')
    await flushPromises()
    await wrapper.findAll('.review-actions button').find(button => button.text() === 'Keep').trigger('click')
    await flushPromises()

    expect(api.reviewConstitutionItem).toHaveBeenCalledWith('constitution-1', { action: 'keep' })
  })

  const button = (wrapper, text) => wrapper.findAll('button').find(item => item.text() === text)
  async function openTab(wrapper, name) {
    await flushPromises()
    await wrapper.findAll('.tab-button').find(tab => tab.text().includes(name)).trigger('click')
    await flushPromises()
  }

  it('sends unknown dates and a missing reason as empty', async () => {
    const wrapper = mountView()
    await openTab(wrapper, 'Memory Review')
    expect(wrapper.find('.statement-dates').text()).toContain('Start unknown')

    await button(wrapper, 'Changed…').trigger('click')
    await wrapper.find('.changed-form').trigger('submit')
    await flushPromises()

    expect(api.changeStatement).toHaveBeenCalledWith('record-1', {
      kind: 'no_longer_true', valid_until: null, why: null
    })
    expect(wrapper.find('.changed-form').exists()).toBe(false)
  })

  it('says when a statement is not used yet', async () => {
    const [started] = await api.getReview()
    const record = { ...started.record, id: 'later', valid_from: new Date(Date.now() + 864e5).toISOString() }
    started.record.valid_from = '2026-03-04T00:00:00Z'
    api.getReview.mockResolvedValue([started, { ...started, record }])
    const wrapper = mountView()
    await openTab(wrapper, 'Memory Review')

    const dates = wrapper.findAll('.statement-dates').map(item => item.text().includes('Not used until then'))
    expect(dates).toEqual([false, true])
  })

  it('replaces a statement with typed text or with one that is true now', async () => {
    const wrapper = mountView()
    await openTab(wrapper, 'Memory Review')
    await button(wrapper, 'Changed…').trigger('click')
    const form = wrapper.find('.changed-form')
    await form.find('input[value="replaced"]').setValue()
    expect(button(wrapper, 'Save').attributes('disabled')).toBeDefined()

    const [newText, why] = form.findAll('textarea')
    await form.find('input[type="date"]').setValue('2026-03-04')
    await why.setValue(' It worked,\ntwice ')
    await form.find('select').setValue('constitution-1')
    await form.trigger('submit')
    await flushPromises()
    const change = {
      kind: 'replaced',
      changed_on: new Date(2026, 2, 4).toISOString(),
      why: ' It worked,\ntwice ',
      new_text: null,
      statement_id: 'constitution-1'
    }
    expect(api.changeStatement).toHaveBeenLastCalledWith('record-1', change)

    api.changeStatement.mockRejectedValue('The end date is before the start date')
    await button(wrapper, 'Changed…').trigger('click')
    await wrapper.find('.changed-form input[value="replaced"]').setValue()
    await wrapper.find('.changed-form textarea').setValue(' Prefers a working demo ')
    await wrapper.find('.changed-form').trigger('submit')
    await flushPromises()
    expect(api.changeStatement).toHaveBeenLastCalledWith('record-1', {
      ...change, changed_on: null, why: null, new_text: 'Prefers a working demo', statement_id: null
    })
    // A refused change keeps what was typed.
    expect(wrapper.text()).toContain('The end date is before the start date')
    expect(wrapper.find('.changed-form textarea').element.value).toBe(' Prefers a working demo ')
    expect(newText.exists()).toBe(true)
  })

  it('shows whose words a learned case has and lets the user approve it', async () => {
    const item = {
      id: 'case-1',
      state: 'candidate',
      pick: 'debate_side',
      situation: [{ text: 'Sell the van?', speaker: null }],
      options: [],
      picked: [{ text: 'Sell it while it runs', speaker: 'Model A' }],
      reasons: [{ text: 'I never use it.', speaker: null }],
      decided_at: '2026-03-04T12:00:00Z',
      local_only: false,
      is_hidden: false,
      source_title: 'Van repair'
    }
    api.listLearnedCases.mockResolvedValue([
      item,
      { ...item, id: 'case-2', picked: [], local_only: true, is_hidden: true, source_title: null },
      { ...item, id: 'case-3', state: 'endorsed' }
    ])
    api.reviewLearnedCase.mockResolvedValue({})
    const wrapper = mountView()
    await openTab(wrapper, 'Learned Cases')

    const [first, second, ...others] = wrapper.findAll('.case-card')
    expect(others).toEqual([])
    expect(first.find('h3').text()).toBe('Sell it while it runs written by Model A')
    expect(first.text()).toContain('Van repair')
    expect(first.findAll('dd').map(quote => quote.text())).toEqual(['I never use it.', 'Sell the van?'])
    expect(first.findAll('.chip')).toEqual([])
    for (const text of ['You picked neither side', 'Deleted chat', 'Local only', 'Held back for privacy']) {
      expect(second.text()).toContain(text)
    }

    await button(first, 'Approve').trigger('click')
    await flushPromises()
    expect(api.reviewLearnedCase).toHaveBeenCalledWith('case-1', 'endorsed')

    await wrapper.find('.panel-header select').setValue('endorsed')
    expect(wrapper.findAll('.case-card')).toHaveLength(1)
    expect(button(wrapper.find('.case-card'), 'Approve')).toBeUndefined()
  })

  it('counts waiting cases on the overview and names the question of each ranked answer', async () => {
    const quote = (text, speaker = null, question) => ({ text, speaker, question })
    api.listLearnedCases.mockResolvedValue([{
      id: 'case-1',
      state: 'candidate',
      pick: 'ranking',
      situation: [quote('And the bike?'), quote('Sell the van?')],
      options: [],
      picked: [quote('Keep it.', 'Model A', 0), quote('Sell it.', 'Model A', 1), quote('No.', 'Model B', 0)],
      reasons: [quote('The bike is worth more.')],
      decided_at: '2026-03-04T12:00:00Z',
      local_only: false,
      is_hidden: false,
      source_title: 'Van repair'
    }])
    const wrapper = mountView()
    await flushPromises()
    const tile = wrapper.findAll('.metric-tile').find(item => item.text().includes('Learned Cases'))
    expect(tile.find('strong').text()).toBe('1')
    await tile.trigger('click')

    const card = wrapper.find('.case-card')
    expect(card.findAll('h3').map(quote => quote.text())).toEqual([
      'Question 1: Keep it. written by Model A',
      'Question 2: Sell it. written by Model A',
      'Question 1: No. written by Model B'
    ])
    expect(card.findAll('dd').map(quote => quote.text())).toEqual([
      'The bike is worth more.', 'Question 1: And the bike?', 'Question 2: Sell the van?'
    ])
  })

  it('offers Private on a closed principle', async () => {
    const [item] = await api.listConstitutionItems()
    api.listConstitutionItems.mockResolvedValue([{ ...item, has_ended: true }])
    const wrapper = mountView()
    await openTab(wrapper, 'Constitution')
    for (const action of ['Private', 'No Train', 'Reject']) {
      await wrapper.findAll('details button').find(item => item.text() === action).trigger('click')
    }
    await flushPromises()
    expect(api.reviewConstitutionItem.mock.calls).toEqual(
      ['private', 'no_train', 'reject'].map(action => ['constitution-1', { action }])
    )
  })

  it('hides the review buttons of a card while its form is open', async () => {
    const [item] = await api.listConstitutionItems()
    api.listConstitutionItems.mockResolvedValue([item, { ...item, id: 'constitution-2', has_ended: true }])
    const wrapper = mountView()
    for (const [tab, selector, name] of [
      ['Memory Review', '.record-card', 'Endorse'],
      ['Constitution', '.constitution-card', 'Keep'],
      ['Constitution', 'details .constitution-card', 'Keep']
    ]) {
      await openTab(wrapper, tab)
      const card = wrapper.find(selector)
      const reviewButton = () => card.findAll('button').some(item => item.text() === name)
      expect(reviewButton(), selector).toBe(true)
      await button(card, 'Changed…').trigger('click')
      expect(reviewButton(), selector).toBe(false)
      await button(card, 'Cancel').trigger('click')
      expect(reviewButton(), selector).toBe(true)
    }
  })

  it('keeps the stored moment of a day that was not touched', async () => {
    // Midnight of another zone, so not the midnight that this day would be sent as here.
    const until = '2026-03-03T16:30:00Z'
    const from = '2026-01-03T16:30:00Z'
    const [saved] = await api.getReview()
    Object.assign(saved, { has_ended: true })
    Object.assign(saved.record, {
      promotion_state: 'private',
      valid_from: from,
      valid_until: until,
      validity_history: [{ ended: true, valid_until: until, replaced_by: 'constitution-1', why: null }]
    })
    api.getReview.mockResolvedValue([saved])
    const wrapper = mountView()
    await openTab(wrapper, 'Memory Review')
    await wrapper.find('.panel-header select').setValue('ended')
    await button(wrapper, 'Changed…').trigger('click')
    const form = wrapper.find('.changed-form')
    // The saved replacement keeps the state that the user gave it; another one becomes private.
    expect(form.text()).not.toContain('kept private too')
    const [newText, why] = form.findAll('textarea')
    await newText.setValue('Another view')
    expect(form.text()).toContain('kept private too')
    await newText.setValue('')
    await why.setValue('They moved')
    await form.trigger('submit')
    await flushPromises()
    expect(api.changeStatement).toHaveBeenLastCalledWith('record-1', {
      kind: 'replaced', changed_on: until, why: 'They moved', new_text: null, statement_id: 'constitution-1'
    })

    await button(wrapper, 'Changed…').trigger('click')
    await wrapper.find('.changed-form input[value="still_true"]').setValue()
    expect(wrapper.find('.changed-form').text()).toContain('takes away the end date')
    await wrapper.find('.changed-form').trigger('submit')
    await flushPromises()
    expect(api.changeStatement).toHaveBeenLastCalledWith('record-1', { kind: 'still_true', valid_from: from })
  })

  it('says how many copies change, and warns only when something is taken away', async () => {
    const [item] = await api.listConstitutionItems()
    api.listConstitutionItems.mockResolvedValue([
      { ...item, copies: 0 },
      { ...item, id: 'constitution-2', has_ended: true, copies: 2 }
    ])
    const wrapper = mountView()
    await openTab(wrapper, 'Constitution')
    const formText = async selector => {
      const card = wrapper.find(selector)
      await button(card, 'Changed…').trigger('click')
      await card.find('input[value="still_true"]').setValue()
      return card.find('.changed-form').text()
    }
    expect(await formText('details .constitution-card')).toContain('2 exact copies change with it')
    const open = await formText('.constitution-card')
    expect(open).not.toContain('with it')
    // It never had an end, so nothing is lost.
    expect(open).not.toContain('takes away the end date')
  })

  it('shows ended statements only as history, with their reason and replacement', async () => {
    const record = (id, content, extra = {}) => ({
      record: { id, content, kind: 'preference', promotion_state: 'candidate' },
      evidence_count: 0,
      ...extra
    })
    const ended = record('old', 'I live near family', { has_ended: true })
    Object.assign(ended.record, {
      valid_until: null,
      validity_history: [{ ended: true, replaced_by: 'new', why: 'They moved' }]
    })
    api.getReview.mockResolvedValue([ended, record('new', 'I can live abroad', { has_ended: false })])
    const [item] = await api.listConstitutionItems()
    api.listConstitutionItems.mockResolvedValue([{ ...item, has_ended: true }])
    const wrapper = mountView()

    await openTab(wrapper, 'Memory Review')
    expect(wrapper.findAll('.record-card')).toHaveLength(1)
    expect(wrapper.find('.record-card').text()).toContain('I can live abroad')
    // One digest item and one candidate: the ended candidate waits for no review.
    expect(wrapper.findAll('.tab-button').find(tab => tab.text().includes('Memory')).text()).toContain('2')

    await wrapper.find('.panel-header select').setValue('ended')
    const card = wrapper.find('.record-card').text()
    expect(card).toContain('Ended, date unknown')
    expect(card).toContain('Replaced by: I can live abroad')
    expect(card).toContain('Why: They moved')

    await openTab(wrapper, 'Constitution')
    expect(wrapper.find('details .constitution-card').text()).toContain(item.claim)
    expect(wrapper.findAll('.constitution-card')).toHaveLength(1)
  })

  it('shows constitution source labels and expanded inference summary', async () => {
    const wrapper = mountView()
    await flushPromises()

    await wrapper.findAll('.tab-button').find(button => button.text().includes('Constitution')).trigger('click')
    await flushPromises()

    expect(wrapper.text()).toContain('Behavior Inference')
    expect(wrapper.text()).toContain('Prompt submitted')

    await wrapper.findAll('button').find(button => button.text() === 'Run Constitution').trigger('click')
    await flushPromises()

    expect(wrapper.text()).toContain('1 active')
    expect(wrapper.text()).toContain('6 behavior events')
    expect(wrapper.text()).toContain('1 interviews')
    expect(wrapper.text()).toContain('1 findings')
    expect(wrapper.text()).toContain('3 stale items removed')
    expect(wrapper.text()).toContain('2 stale records removed')
  })

  it('opens the evidence drawer for a user record', async () => {
    const wrapper = mountView()
    await flushPromises()

    await wrapper.findAll('.tab-button').find(button => button.text().includes('Memory Review')).trigger('click')
    await flushPromises()
    await wrapper.findAll('button').find(button => button.text() === 'Evidence').trigger('click')
    await flushPromises()

    expect(api.resolveEvidence).toHaveBeenCalledWith('record-1')
    expect(wrapper.text()).toContain('Implement this with tests.')
    expect(wrapper.text()).toContain('openai/gpt-4o')
    expect(wrapper.text()).not.toContain('raw payload text')
  })

  it('shows the cited text and source of evidence that has no trace event', async () => {
    api.resolveEvidence.mockResolvedValue([{
      event_id: 'note-1',
      event_type: null,
      created_at: null,
      session_id: '',
      source_label: 'Interviewee_answer.md',
      excerpt: 'I need a working demo before I commit.'
    }])
    const wrapper = mountView()
    await flushPromises()

    await wrapper.findAll('.tab-button').find(button => button.text().includes('Memory Review')).trigger('click')
    await flushPromises()
    await wrapper.findAll('button').find(button => button.text() === 'Evidence').trigger('click')
    await flushPromises()

    const item = wrapper.find('.evidence-item')
    expect(item.text()).toContain('I need a working demo before I commit.')
    expect(item.text()).toContain('Interviewee_answer.md')
    expect(item.text()).not.toContain('Unknown')
  })

  it('saves setup cards as constitution seed evidence', async () => {
    const wrapper = mountView()
    await flushPromises()

    await wrapper.findAll('.tab-button').find(button => button.text().includes('Setup')).trigger('click')
    await flushPromises()
    const textareas = wrapper.findAll('textarea')
    expect(wrapper.text()).toContain('Twin Identity')
    expect(wrapper.html().indexOf('Twin Identity')).toBeLessThan(wrapper.html().indexOf('Operating Priors'))
    await wrapper.find('input[aria-label="Twin name"]').setValue('Alex Chen')
    await wrapper.find('input[aria-label="Twin role"]').setValue('founder deciding from product evidence')
    await textareas[0].setValue('reviewed notes only\nuploaded interviews')
    await textareas[1].setValue('evidence-backed work\nfast feedback')
    await wrapper.findAll('button').find(button => button.text() === 'Save Setup').trigger('click')
    await flushPromises()

    expect(api.saveConstitutionSetup).toHaveBeenCalledWith(expect.objectContaining({
      twin_name: 'Alex Chen',
      twin_role: 'founder deciding from product evidence',
      source_boundaries: ['reviewed notes only', 'uploaded interviews'],
      values: ['evidence-backed work', 'fast feedback']
    }))
  })

  it('keeps Save Setup disabled when the stored setup could not be read', async () => {
    api.getConstitutionSetup.mockRejectedValue(new Error('unreadable'))
    const wrapper = mountView()
    await flushPromises()

    await wrapper.findAll('.tab-button').find(button => button.text().includes('Setup')).trigger('click')
    const save = wrapper.findAll('button').find(button => button.text() === 'Save Setup')
    expect(save.attributes('disabled')).toBeDefined()
  })

  it('shows the tutorial, can dismiss it, and reopens the full guide', async () => {
    const wrapper = mountView()
    await flushPromises()

    expect(wrapper.text()).toContain('How To Use')
    await wrapper.findAll('button').find(button => button.text() === 'Dismiss').trigger('click')
    await flushPromises()

    expect(localStorage.getItem('grafyn.twinWorkspaceTutorial.dismissed')).toBe('true')
    await wrapper.findAll('.tab-button').find(button => button.text().includes('Guide')).trigger('click')
    await flushPromises()

    expect(wrapper.text()).toContain('Canvas Buttons')
    expect(wrapper.text()).toContain('Create Reflection Card')
    expect(wrapper.text()).toContain('Export Benchmark')
  })

  it('exports the decision benchmark from Overview and has no Config tab', async () => {
    const wrapper = mountView()
    await flushPromises()

    const labels = wrapper.findAll('button').map(button => button.text())
    expect(labels).not.toContain('Config')
    expect(labels).not.toContain('Run Records')

    await wrapper.findAll('button').find(button => button.text() === 'Export Benchmark').trigger('click')
    await flushPromises()
    expect(api.exportData).toHaveBeenCalledWith({ bundle_name: 'decision-mirror-benchmark' })
  })
})
