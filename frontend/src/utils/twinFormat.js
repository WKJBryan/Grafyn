// Pure formatting/labeling helpers shared across Twin Workspace components and
// the twin Pinia store.

export function splitLines(value) {
  return value
    .split('\n')
    .map(line => line.trim())
    .filter(Boolean)
}

export function decisionState(item) {
  if (item.prediction_sealed) return 'is-sealed'
  if (item.episode.agreement === true) return 'is-match'
  if (item.episode.agreement === false) return 'is-miss'
  if (!item.episode.outcome) return 'is-pending'
  return ''
}

export function decisionChips(item) {
  const chips = []
  if (item.prediction_sealed) chips.push({ id: 'sealed', label: 'Sealed', cls: 'chip-sealed' })
  if (item.episode.agreement === true) chips.push({ id: 'match', label: 'Matched', cls: 'chip-match' })
  if (item.episode.agreement === false) chips.push({ id: 'miss', label: 'Missed', cls: 'chip-miss' })
  if (!item.episode.outcome) chips.push({ id: 'pending', label: 'Outcome pending', cls: 'chip-pending' })
  return chips
}

export function actionLabel(action) {
  return {
    keep: 'Keep',
    soften: 'Soften',
    not_me: 'Not Me',
    private: 'Private',
    no_train: 'No Train',
    reject: 'Reject'
  }[action] || action
}

export function statusLabel(value) {
  return String(value || 'unknown')
    .split('_')
    .map(part => part.charAt(0).toUpperCase() + part.slice(1))
    .join(' ')
}

export function recordFilterLabel(value) {
  return value === 'ended' ? 'No longer true' : statusLabel(value)
}

export function kindLabel(value) {
  return statusLabel(value)
}

export function dimensionLabel(value) {
  return statusLabel(value || 'general')
}

export function formatPercent(value) {
  return `${Math.round((value || 0) * 100)}%`
}

export function sourceTypeLabel(value) {
  const labels = {
    note: 'Note',
    behavior: 'Behavior',
    'interview-question': 'Interview Question',
    'interview-answer': 'Interview Answer',
    decision: 'Decision',
    setup: 'Setup',
    approved_record: 'Approved Record',
    candidate_record: 'Candidate Record',
    constitution_item: 'Constitution',
    action_gap: 'Action Gap'
  }
  return labels[value] || statusLabel(value)
}

export function constitutionSourceLabel(item) {
  if (item.source) return sourceTypeLabel(item.source)
  const first = item.evidence_refs?.[0]
  return sourceTypeLabel(first?.source_type || 'evidence')
}

export function constitutionEvidenceLabels(item) {
  const labels = new Set()
  for (const ref of item.evidence_refs || []) {
    if (ref.source_type) labels.add(sourceTypeLabel(ref.source_type))
    if (ref.source_label) labels.add(ref.source_label)
  }
  return [...labels].slice(0, 4)
}

export function constitutionRunSummary(summary = {}) {
  const parts = [
    `${summary.created_constitution_items || 0} items`,
    `${summary.created_action_gaps || 0} gaps`
  ]
  if (summary.auto_active_items) parts.push(`${summary.auto_active_items} active`)
  if (summary.review_candidate_items) parts.push(`${summary.review_candidate_items} review`)
  if (summary.scanned_behavior_events) parts.push(`${summary.scanned_behavior_events} behavior events`)
  if (summary.scanned_notes) parts.push(`${summary.scanned_notes} notes`)
  if (summary.scanned_interviews) parts.push(`${summary.scanned_interviews} interviews`)
  if (summary.extracted_research_findings) parts.push(`${summary.extracted_research_findings} findings`)
  if (summary.pruned_stale_constitution_items) parts.push(`${summary.pruned_stale_constitution_items} stale items removed`)
  if (summary.pruned_stale_records) parts.push(`${summary.pruned_stale_records} stale records removed`)
  if (summary.skipped_domain_claims) parts.push(`${summary.skipped_domain_claims} skipped`)
  return `Constitution: ${parts.join(' / ')}`
}

export function feedbackEventLabel(event = {}) {
  return statusLabel(event.payload?.feedback_type || event.event_type || 'feedback')
}

export function feedbackEventNote(event = {}) {
  return event.payload?.rationale
    || event.payload?.content
    || event.payload?.response?.response_excerpt
    || event.payload?.response?.response_content
    || 'Feedback recorded'
}

export function formatDay(value) {
  return value ? new Date(value).toLocaleDateString() : ''
}

// A date input holds a local day; it is stored as the local midnight of that day.
export function isoToDay(value) {
  if (!value) return ''
  const date = new Date(value)
  const pad = (number, length) => String(number).padStart(length, '0')
  return `${pad(date.getFullYear(), 4)}-${pad(date.getMonth() + 1, 2)}-${pad(date.getDate(), 2)}`
}

export function dayToIso(day) {
  return day ? new Date(`${day}T00:00`).toISOString() : null
}

export function formatDate(value) {
  return value ? new Date(value).toLocaleString() : ''
}

export function eventLabel(value) {
  return statusLabel(value)
}
