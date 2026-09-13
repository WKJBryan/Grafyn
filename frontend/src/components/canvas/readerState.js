export const responseKey = node => `${node.tileId}:${node.modelId}`

export function readerWidth(width, available) {
  return Math.max(320, Math.min(Number(width) || 440, Math.max(320, available - 320)))
}

export function restoreReaderState(saved = {}, nodes = [], available = 1280) {
  const valid = item => item && nodes.some(node => node.tileId === item.tile_id && node.modelId === item.model_id)
  const selected = (saved.selected_responses || []).filter(valid)
  const active = valid(saved.active_response) ? saved.active_response : selected[0] || null
  const tab = ['read', 'compare', 'branch', 'note'].includes(saved.tab) ? saved.tab : 'read'
  const mode = ['dock', 'expanded'].includes(saved.mode) && (active || tab === 'note') ? saved.mode : 'closed'
  return {
    mode: mode === 'dock' && available < 700 ? 'expanded' : mode,
    width: readerWidth(saved.width, available), active_response: active,
    selected_responses: selected, tab: tab === 'compare' && selected.length !== 2 ? 'read' : tab,
    scroll_positions: Object.fromEntries(Object.entries(saved.scroll_positions || {}).filter(([key, value]) =>
      nodes.some(node => responseKey(node) === key) && Number.isFinite(value) && value >= 0))
  }
}
