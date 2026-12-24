import { defineStore } from 'pinia'
import { computed, reactive, ref } from 'vue'
import { twin as twinApi } from '@/api/client'
import { splitLines, constitutionRunSummary, statusLabel } from '@/utils/twinFormat'

const SETUP_LINE_FIELDS = ['values', 'tastes', 'constraints', 'somatic_cues', 'action_tendencies']
const TUTORIAL_STORAGE_KEY = 'grafyn.twinWorkspaceTutorial.dismissed'

/**
 * Owns all Twin Workspace UI state and API calls (`TwinReviewView.vue` and its
 * per-tab components under `components/twin/`).
 */
export const useTwinStore = defineStore('twin', () => {
  // What the setup form was last loaded with or saved as
  let savedSetup = {}

  // State
  const activeTab = ref('overview')
  const reviewRecords = ref([])
  const memoryDigestItems = ref([])
  const constitutionItems = ref([])
  const actionGaps = ref([])
  const decisions = ref([])
  const learnedCases = ref([])
  const selectedCaseState = ref('candidate')
  const selectedRecordState = ref('candidate')
  const selectedRecordId = ref(null)
  const selectedEvidence = ref([])
  const evidenceLoading = ref(false)
  const runningConstitutionInference = ref(false)
  const savingSetup = ref(false)
  const exportingBenchmark = ref(false)
  const message = ref(null)
  const setupLoaded = ref(false)
  const showTutorialIntro = ref(localStorage.getItem(TUTORIAL_STORAGE_KEY) !== 'true')
  const setupDraft = reactive({
    twin_name: '',
    twin_role: '',
    source_boundaries: '',
    values: '',
    tastes: '',
    constraints: '',
    somatic_cues: '',
    action_tendencies: ''
  })

  // Getters
  const openConstitutionItems = computed(() => constitutionItems.value.filter(item => !item.has_ended))
  const endedConstitutionItems = computed(() => constitutionItems.value.filter(item => item.has_ended))
  // Records and Constitution items alike: each can replace the other
  const statements = computed(() => [
    ...reviewRecords.value.map(({ record, has_ended }) => ({
      id: record.id,
      text: record.content,
      has_ended,
      is_rejected: record.promotion_state === 'rejected'
    })),
    ...constitutionItems.value.map(item => ({
      id: item.id,
      text: item.claim,
      has_ended: item.has_ended,
      is_rejected: ['rejected', 'not_me'].includes(item.status)
    }))
  ])
  const activeConstitutionCount = computed(() =>
    openConstitutionItems.value.filter(item => ['active', 'candidate', 'softened'].includes(item.status)).length
  )
  const activeActionGapCount = computed(() =>
    actionGaps.value.filter(gap => ['active', 'candidate', 'softened'].includes(gap.status)).length
  )
  const pendingReviewCount = computed(() =>
    memoryDigestItems.value.length
      + reviewRecords.value.filter(item => !item.has_ended && item.record.promotion_state === 'candidate').length
  )
  const pendingOutcomeCount = computed(() =>
    decisions.value.filter(item => !item.episode.outcome).length
  )
  const pendingCaseCount = computed(() =>
    learnedCases.value.filter(item => item.state === 'candidate').length
  )
  const filteredCases = computed(() =>
    learnedCases.value.filter(item => item.state === selectedCaseState.value)
  )
  const healthSummary = computed(() =>
    `${openConstitutionItems.value.length} principles / ${actionGaps.value.length} gaps / ${decisions.value.length} decisions`
  )
  const recentDecisions = computed(() => decisions.value.slice(0, 4))
  const topActionGaps = computed(() => actionGaps.value.slice(0, 4))
  const filteredReviewRecords = computed(() =>
    reviewRecords.value.filter(item => selectedRecordState.value === 'ended'
      ? item.has_ended
      : !item.has_ended && item.record.promotion_state === selectedRecordState.value)
  )
  const groupedConstitution = computed(() => {
    const groups = new Map()
    for (const item of openConstitutionItems.value) {
      const key = item.dimension || 'general'
      if (!groups.has(key)) groups.set(key, [])
      groups.get(key).push(item)
    }
    return [...groups.entries()]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([dimension, items]) => ({ dimension, items }))
  })

  // Actions
  async function loadWorkspace() {
    try {
      const [
        review,
        digest,
        constitution,
        gaps,
        decisionRows,
        cases
      ] = await Promise.all([
        twinApi.getReview(),
        twinApi.listMemoryDigest(),
        twinApi.listConstitutionItems(),
        twinApi.listActionGaps(),
        twinApi.listDecisionEpisodes(),
        twinApi.listLearnedCases()
      ])
      reviewRecords.value = review
      memoryDigestItems.value = digest
      constitutionItems.value = constitution
      actionGaps.value = gaps
      decisions.value = decisionRows
      learnedCases.value = cases
    } catch (err) {
      showMessage('error', err.message || 'Failed to load twin workspace')
    }
  }

  // Not part of loadWorkspace: that runs after every action and would replace typed text
  async function loadDrafts() {
    setupLoaded.value = false
    try {
      loadSetupDraft(await twinApi.getConstitutionSetup())
      setupLoaded.value = true
    } catch (err) {
      showMessage('error', err.message || 'Failed to load setup')
    }
  }

  async function runConstitutionInference() {
    runningConstitutionInference.value = true
    try {
      const summary = await twinApi.runConstitutionInference()
      await loadWorkspace()
      showMessage('success', constitutionRunSummary(summary), 4500)
    } catch (err) {
      showMessage('error', err.message || 'Failed to run constitution inference')
    } finally {
      runningConstitutionInference.value = false
    }
  }

  async function reviewConstitutionItem(id, action) {
    try {
      await twinApi.reviewConstitutionItem(id, { action })
      await loadWorkspace()
      showMessage('success', 'Updated constitution item', 1800)
    } catch (err) {
      showMessage('error', err.message || 'Failed to update constitution item')
    }
  }

  async function reviewActionGap(id, action) {
    try {
      await twinApi.reviewActionGap(id, { action })
      await loadWorkspace()
      showMessage('success', 'Updated action gap', 1800)
    } catch (err) {
      showMessage('error', err.message || 'Failed to update action gap')
    }
  }

  async function reviewMemoryDigestItem(id, action) {
    try {
      await twinApi.reviewMemoryDigestItem(id, { action })
      await loadWorkspace()
      showMessage('success', 'Updated digest item', 1800)
    } catch (err) {
      showMessage('error', err.message || 'Failed to update digest item')
    }
  }

  async function setPromotion(recordId, promotionState) {
    try {
      await twinApi.setPromotion(recordId, promotionState, null)
      await loadWorkspace()
      showMessage('success', `Set record to ${statusLabel(promotionState)}`, 1800)
    } catch (err) {
      showMessage('error', err.message || 'Failed to update record')
    }
  }

  async function reviewCase(id, state) {
    try {
      await twinApi.reviewLearnedCase(id, state)
      await loadWorkspace()
      showMessage('success', `Set case to ${statusLabel(state)}`, 1800)
    } catch (err) {
      showMessage('error', err.message || err || 'Failed to update case')
    }
  }

  // Returns whether it was saved, so the form can stay open with what was typed
  async function changeStatement(id, change) {
    let count
    try {
      count = await twinApi.changeStatement(id, change)
    } catch (err) {
      showMessage('error', err.message || err || 'Failed to save the change')
      return false
    }
    let text = count > 1 ? `Updated ${count} statements with this text` : 'Updated'
    if (setupLoaded.value) {
      try {
        mergeSetupLines(await twinApi.getConstitutionSetup())
      } catch {
        // The form can still hold a line that is closed now, and saving it would make the line
        // true again. Not loaded means that it cannot be saved.
        setupLoaded.value = false
        text += '. Open this page again before you save Setup.'
      }
    }
    await loadWorkspace()
    showMessage('success', text, 2500)
    return true
  }

  async function openEvidence(recordId) {
    selectedRecordId.value = recordId
    selectedEvidence.value = []
    evidenceLoading.value = true
    try {
      const evidence = await twinApi.resolveEvidence(recordId)
      if (selectedRecordId.value === recordId) selectedEvidence.value = evidence
    } catch (err) {
      showMessage('error', err.message || 'Failed to load evidence')
    } finally {
      if (selectedRecordId.value === recordId) evidenceLoading.value = false
    }
  }

  async function updateDecisionOutcome(id, update) {
    try {
      const payload = { ...update }
      if (payload.regret_score == null) delete payload.regret_score
      await twinApi.updateDecisionOutcome(id, payload)
      await loadWorkspace()
      showMessage('success', 'Updated decision outcome', 1800)
    } catch (err) {
      showMessage('error', err.message || 'Failed to update decision')
    }
  }

  async function saveSetup() {
    savingSetup.value = true
    try {
      const saved = await twinApi.saveConstitutionSetup({
        twin_name: setupDraft.twin_name.trim(),
        twin_role: setupDraft.twin_role.trim(),
        source_boundaries: splitLines(setupDraft.source_boundaries),
        values: splitLines(setupDraft.values),
        tastes: splitLines(setupDraft.tastes),
        constraints: splitLines(setupDraft.constraints),
        somatic_cues: splitLines(setupDraft.somatic_cues),
        action_tendencies: splitLines(setupDraft.action_tendencies)
      })
      loadSetupDraft(saved)
      await loadWorkspace()
      showMessage('success', 'Saved setup', 2000)
    } catch (err) {
      showMessage('error', err.message || 'Failed to save setup')
    } finally {
      savingSetup.value = false
    }
  }

  async function exportDecisionBenchmark() {
    exportingBenchmark.value = true
    try {
      const bundle = await twinApi.exportData({ bundle_name: 'decision-mirror-benchmark' })
      showMessage(
        'success',
        `Exported benchmark: ${bundle.decision_mirror_benchmark?.count || 0} decisions to ${bundle.output_dir}`,
        15000
      )
    } catch (err) {
      showMessage('error', err.message || 'Failed to export benchmark')
    } finally {
      exportingBenchmark.value = false
    }
  }

  function dismissTutorial() {
    localStorage.setItem(TUTORIAL_STORAGE_KEY, 'true')
    showTutorialIntro.value = false
  }

  // Closing or replacing a principle from Setup moves its saved line. Take over only such
  // lines: the form can hold typed text that is not saved yet.
  function mergeSetupLines(setup) {
    for (const field of SETUP_LINE_FIELDS) {
      const before = savedSetup?.[field] || []
      const after = setup?.[field] || []
      if (before.join('\n') === after.join('\n')) continue
      const lines = splitLines(setupDraft[field]).filter(line => after.includes(line) || !before.includes(line))
      const added = after.filter(line => !before.includes(line) && !lines.includes(line))
      setupDraft[field] = [...lines, ...added].join('\n')
    }
    savedSetup = setup
  }

  function loadSetupDraft(setup) {
    savedSetup = setup
    setupDraft.twin_name = setup?.twin_name || ''
    setupDraft.twin_role = setup?.twin_role || ''
    setupDraft.source_boundaries = (setup?.source_boundaries || []).join('\n')
    setupDraft.values = (setup?.values || []).join('\n')
    setupDraft.tastes = (setup?.tastes || []).join('\n')
    setupDraft.constraints = (setup?.constraints || []).join('\n')
    setupDraft.somatic_cues = (setup?.somatic_cues || []).join('\n')
    setupDraft.action_tendencies = (setup?.action_tendencies || []).join('\n')
  }

  function showMessage(type, text, duration = 3500) {
    message.value = { type, text }
    setTimeout(() => {
      if (message.value?.text === text) message.value = null
    }, duration)
  }

  return {
    // State
    activeTab,
    reviewRecords,
    memoryDigestItems,
    constitutionItems,
    actionGaps,
    decisions,
    learnedCases,
    selectedCaseState,
    selectedRecordState,
    selectedRecordId,
    selectedEvidence,
    evidenceLoading,
    runningConstitutionInference,
    savingSetup,
    exportingBenchmark,
    message,
    showTutorialIntro,
    setupLoaded,
    setupDraft,
    // Getters
    openConstitutionItems,
    endedConstitutionItems,
    statements,
    activeConstitutionCount,
    activeActionGapCount,
    pendingReviewCount,
    pendingOutcomeCount,
    pendingCaseCount,
    filteredCases,
    healthSummary,
    recentDecisions,
    topActionGaps,
    filteredReviewRecords,
    groupedConstitution,
    // Actions
    loadWorkspace,
    loadDrafts,
    runConstitutionInference,
    reviewConstitutionItem,
    reviewActionGap,
    reviewMemoryDigestItem,
    setPromotion,
    reviewCase,
    changeStatement,
    openEvidence,
    updateDecisionOutcome,
    saveSetup,
    exportDecisionBenchmark,
    dismissTutorial,
    showMessage
  }
})
