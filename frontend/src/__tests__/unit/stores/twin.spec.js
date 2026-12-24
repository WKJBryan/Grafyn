import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useTwinStore } from '@/stores/twin'
import * as apiClient from '@/api/client'

describe('Twin Store', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.restoreAllMocks()
    localStorage.clear()
  })

  it('loads records, digest, constitution, gaps, decisions, and setup', async () => {
    vi.spyOn(apiClient.twin, 'getReview').mockResolvedValue([
      { record: { id: 'r1', promotion_state: 'candidate' }, evidence_count: 1 }
    ])
    vi.spyOn(apiClient.twin, 'listMemoryDigest').mockResolvedValue([{ id: 'd1' }])
    vi.spyOn(apiClient.twin, 'listConstitutionItems').mockResolvedValue([
      { id: 'c1', dimension: 'values', status: 'active' }
    ])
    vi.spyOn(apiClient.twin, 'listLearnedCases').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listActionGaps').mockResolvedValue([{ id: 'g1', status: 'candidate' }])
    vi.spyOn(apiClient.twin, 'listDecisionEpisodes').mockResolvedValue([
      { episode: { id: 'e1', outcome: null } }
    ])
    vi.spyOn(apiClient.twin, 'getConstitutionSetup').mockResolvedValue({
      twin_name: 'Alex',
      twin_role: 'founder',
      values: ['evidence-backed work']
    })

    const store = useTwinStore()
    await store.loadWorkspace()
    await store.loadDrafts()

    expect(store.reviewRecords).toHaveLength(1)
    expect(store.memoryDigestItems).toHaveLength(1)
    expect(store.constitutionItems).toHaveLength(1)
    expect(store.actionGaps).toHaveLength(1)
    expect(store.decisions).toHaveLength(1)
    expect(store.setupDraft.twin_name).toBe('Alex')
    expect(store.setupDraft.values).toBe('evidence-backed work')
    expect(store.activeConstitutionCount).toBe(1)
    expect(store.activeActionGapCount).toBe(1)
    expect(store.pendingReviewCount).toBe(2)
    expect(store.pendingOutcomeCount).toBe(1)
    expect(store.healthSummary).toBe('1 principles / 1 gaps / 1 decisions')
  })

  it('loadWorkspace sets an error message when the API call fails', async () => {
    vi.spyOn(apiClient.twin, 'getReview').mockRejectedValue(new Error('boom'))
    vi.spyOn(apiClient.twin, 'listMemoryDigest').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listConstitutionItems').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listLearnedCases').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listActionGaps').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listDecisionEpisodes').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'getConstitutionSetup').mockResolvedValue({})

    const store = useTwinStore()
    await store.loadWorkspace()

    expect(store.message).toEqual({ type: 'error', text: 'boom' })
  })

  it('reviewConstitutionItem calls the api with the given action and reloads', async () => {
    vi.spyOn(apiClient.twin, 'getReview').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listMemoryDigest').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listConstitutionItems').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listLearnedCases').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listActionGaps').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listDecisionEpisodes').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'getConstitutionSetup').mockResolvedValue({})
    const reviewSpy = vi.spyOn(apiClient.twin, 'reviewConstitutionItem').mockResolvedValue({})

    const store = useTwinStore()
    store.setupDraft.values = 'typed but not saved'
    await store.reviewConstitutionItem('c1', 'keep')

    expect(store.setupDraft.values).toBe('typed but not saved')
    expect(reviewSpy).toHaveBeenCalledWith('c1', { action: 'keep' })
    expect(store.message.type).toBe('success')
  })

  it('loadDrafts marks the setup as loaded only when it could be read', async () => {
    const setupSpy = vi.spyOn(apiClient.twin, 'getConstitutionSetup').mockRejectedValue(new Error('unreadable'))

    const store = useTwinStore()
    await store.loadDrafts()

    expect(store.setupLoaded).toBe(false)
    expect(store.message).toEqual({ type: 'error', text: 'unreadable' })

    setupSpy.mockResolvedValue({ twin_name: 'Alex' })
    await store.loadDrafts()

    expect(store.setupLoaded).toBe(true)
    expect(store.setupDraft.twin_name).toBe('Alex')
  })

  it('changeStatement takes over a moved setup line and keeps typed text', async () => {
    for (const name of ['getReview', 'listMemoryDigest', 'listConstitutionItems', 'listActionGaps', 'listDecisionEpisodes', 'listLearnedCases']) {
      vi.spyOn(apiClient.twin, name).mockResolvedValue([])
    }
    const setup = vi.spyOn(apiClient.twin, 'getConstitutionSetup')
      .mockResolvedValue({ values: ['Family first', 'Honest work'], tastes: ['clean'] })
    vi.spyOn(apiClient.twin, 'changeStatement').mockResolvedValue(3)
    const store = useTwinStore()
    await store.loadDrafts()
    store.setupDraft.values = 'Family first\nHonest work\nnot saved yet'

    setup.mockResolvedValue({ values: ['Friends too', 'Honest work'], tastes: ['clean'] })
    expect(await store.changeStatement('c1', { kind: 'no_longer_true' })).toBe(true)

    expect(store.setupDraft.values).toBe('Honest work\nnot saved yet\nFriends too')
    expect(store.setupDraft.tastes).toBe('clean')
    expect(store.message.text).toContain('3 statements')
  })

  it('changeStatement counts as saved when only the setup reload fails', async () => {
    const review = vi.spyOn(apiClient.twin, 'getReview').mockResolvedValue([])
    for (const name of ['listMemoryDigest', 'listConstitutionItems', 'listActionGaps', 'listDecisionEpisodes', 'listLearnedCases']) {
      vi.spyOn(apiClient.twin, name).mockResolvedValue([])
    }
    const setup = vi.spyOn(apiClient.twin, 'getConstitutionSetup').mockResolvedValue({ values: ['Closed line'] })
    vi.spyOn(apiClient.twin, 'changeStatement').mockResolvedValue(1)
    const store = useTwinStore()
    await store.loadDrafts()

    setup.mockRejectedValue('locked')
    expect(await store.changeStatement('c1', { kind: 'no_longer_true' })).toBe(true)
    expect(store.message.type).toBe('success')
    expect(review).toHaveBeenCalled()
    // The form still holds the closed line, so it must not be saved.
    expect(store.setupLoaded).toBe(false)
  })

  it('reviewConstitutionItem sets an error message on failure', async () => {
    vi.spyOn(apiClient.twin, 'reviewConstitutionItem').mockRejectedValue(new Error('nope'))

    const store = useTwinStore()
    await store.reviewConstitutionItem('c1', 'keep')

    expect(store.message).toEqual({ type: 'error', text: 'nope' })
  })

  it('reviewActionGap and reviewMemoryDigestItem call their respective api functions', async () => {
    vi.spyOn(apiClient.twin, 'getReview').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listMemoryDigest').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listConstitutionItems').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listLearnedCases').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listActionGaps').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listDecisionEpisodes').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'getConstitutionSetup').mockResolvedValue({})
    const gapSpy = vi.spyOn(apiClient.twin, 'reviewActionGap').mockResolvedValue({})
    const digestSpy = vi.spyOn(apiClient.twin, 'reviewMemoryDigestItem').mockResolvedValue({})

    const store = useTwinStore()
    await store.reviewActionGap('g1', 'soften')
    await store.reviewMemoryDigestItem('d1', 'reject')

    expect(gapSpy).toHaveBeenCalledWith('g1', { action: 'soften' })
    expect(digestSpy).toHaveBeenCalledWith('d1', { action: 'reject' })
  })

  it('setPromotion calls the api and reports the new state', async () => {
    vi.spyOn(apiClient.twin, 'getReview').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listMemoryDigest').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listConstitutionItems').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listLearnedCases').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listActionGaps').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listDecisionEpisodes').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'getConstitutionSetup').mockResolvedValue({})
    const promoSpy = vi.spyOn(apiClient.twin, 'setPromotion').mockResolvedValue({})

    const store = useTwinStore()
    await store.setPromotion('r1', 'endorsed')

    expect(promoSpy).toHaveBeenCalledWith('r1', 'endorsed', null)
    expect(store.message.text).toBe('Set record to Endorsed')
  })

  it('openEvidence loads evidence for a record and tracks loading state', async () => {
    let resolveEvidence
    vi.spyOn(apiClient.twin, 'resolveEvidence').mockImplementation(() => new Promise(resolve => {
      resolveEvidence = resolve
    }))

    const store = useTwinStore()
    const promise = store.openEvidence('r1')
    expect(store.selectedRecordId).toBe('r1')
    expect(store.evidenceLoading).toBe(true)

    resolveEvidence([{ event_id: 'evt-1' }])
    await promise

    expect(store.evidenceLoading).toBe(false)
    expect(store.selectedEvidence).toEqual([{ event_id: 'evt-1' }])
  })

  it('openEvidence ignores a slow response for a record that is no longer selected', async () => {
    let resolveFirst
    vi.spyOn(apiClient.twin, 'resolveEvidence')
      .mockReturnValueOnce(new Promise(resolve => { resolveFirst = resolve }))
      .mockResolvedValueOnce([{ event_id: 'second' }])

    const store = useTwinStore()
    const first = store.openEvidence('r1')
    await store.openEvidence('r2')
    resolveFirst([{ event_id: 'first' }])
    await first

    expect(store.selectedEvidence).toEqual([{ event_id: 'second' }])
  })

  it('openEvidence sets an error message and stops loading on failure', async () => {
    vi.spyOn(apiClient.twin, 'resolveEvidence').mockRejectedValue(new Error('evidence failed'))

    const store = useTwinStore()
    await store.openEvidence('r1')

    expect(store.evidenceLoading).toBe(false)
    expect(store.message).toEqual({ type: 'error', text: 'evidence failed' })
  })

  it('saveSetup splits textarea drafts into arrays before calling the api', async () => {
    vi.spyOn(apiClient.twin, 'getReview').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listMemoryDigest').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listConstitutionItems').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listLearnedCases').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listActionGaps').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'listDecisionEpisodes').mockResolvedValue([])
    vi.spyOn(apiClient.twin, 'getConstitutionSetup').mockResolvedValue({})
    const saveSpy = vi.spyOn(apiClient.twin, 'saveConstitutionSetup').mockResolvedValue({ twin_name: 'Alex Chen', values: ['as stored'] })

    const store = useTwinStore()
    store.setupDraft.twin_name = ' Alex Chen '
    store.setupDraft.twin_role = ' founder '
    store.setupDraft.values = 'evidence-backed work\nfast feedback'

    await store.saveSetup()

    expect(saveSpy).toHaveBeenCalledWith(expect.objectContaining({
      twin_name: 'Alex Chen',
      twin_role: 'founder',
      values: ['evidence-backed work', 'fast feedback']
    }))
    expect(store.setupDraft.values).toBe('as stored')
  })

  it('dismissTutorial persists the dismissal and clears the intro flag', () => {
    const store = useTwinStore()
    expect(store.showTutorialIntro).toBe(true)

    store.dismissTutorial()

    expect(store.showTutorialIntro).toBe(false)
    expect(localStorage.getItem('grafyn.twinWorkspaceTutorial.dismissed')).toBe('true')
  })

  it('exportDecisionBenchmark reports the exported decision count and the folder', async () => {
    vi.spyOn(apiClient.twin, 'exportData').mockResolvedValue({
      output_dir: 'C:\\data\\exports\\benchmark',
      decision_mirror_benchmark: { count: 4 }
    })

    const store = useTwinStore()
    await store.exportDecisionBenchmark()

    expect(store.message.text).toBe('Exported benchmark: 4 decisions to C:\\data\\exports\\benchmark')
    expect(store.exportingBenchmark).toBe(false)
  })
})
