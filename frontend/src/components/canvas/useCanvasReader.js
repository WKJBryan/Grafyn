import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { restoreReaderState } from './readerState'

export function useCanvasReader({ session, nodes, selectedNodes, store, emit, availableWidth }) {
  const readerState = ref(restoreReaderState())
  const drafts = ref({})
  const cachedStates = new Map()
  let readerSessionId = null
  const activeResponse = computed(() => {
    const active = readerState.value.active_response
    return nodes.value.find(node => node.tileId === active?.tile_id && node.modelId === active?.model_id) || null
  })
  const readerResponses = computed(() => readerState.value.selected_responses.map(item =>
    nodes.value.find(node => node.tileId === item.tile_id && node.modelId === item.model_id)).filter(Boolean))
  const draftKey = computed(() => `${readerSessionId}:${activeResponse.value?.tileId}:${activeResponse.value?.modelId}`)
  const branchDraft = computed({
    get: () => drafts.value[draftKey.value] || { prompt: '', contextMode: 'full_history', models: [] },
    set: value => { drafts.value[draftKey.value] = value }
  })
  const readerDirty = computed(() => Object.entries(drafts.value).some(([key, draft]) => key.startsWith(`${readerSessionId}:`) && draft.prompt?.trim()))
  function persistReader() {
    if (!readerSessionId) return
    const state = JSON.parse(JSON.stringify(readerState.value))
    cachedStates.set(readerSessionId, state)
    store.updateReaderState?.(state, readerSessionId)
    emit('reader-state-change', { sessionId: readerSessionId, state })
  }
  watch(() => session.value?.id, id => {
    persistReader()
    readerSessionId = id || null
    readerState.value = restoreReaderState(cachedStates.get(id) || session.value?.reader_state || {}, nodes.value, availableWidth.value)
    selectedNodes.value = readerState.value.selected_responses.map(item => `llm:${item.tile_id}:${item.model_id}`)
  }, { immediate: true })
  watch(readerState, persistReader, { deep: true })
  watch(selectedNodes, ids => {
    const selection = ids.map(id => nodes.value.find(node => id === `llm:${node.tileId}:${node.modelId}`)).filter(Boolean)
    readerState.value = { ...readerState.value, selected_responses: selection.map(node => ({ tile_id: node.tileId, model_id: node.modelId })) }
  }, { deep: true })
  watch(() => nodes.value.map(node => `${node.tileId}:${node.modelId}`).join('|'), () => {
    readerState.value = restoreReaderState(readerState.value, nodes.value, availableWidth.value)
  })
  function openReader(tileId, modelId, tab = 'read') {
    if (tileId && modelId) {
      readerState.value = { ...readerState.value, active_response: { tile_id: tileId, model_id: modelId } }
      const key = `llm:${tileId}:${modelId}`
      if (!selectedNodes.value.includes(key)) selectedNodes.value = [key]
    }
    readerState.value = { ...readerState.value, tab, mode: tab === 'compare' || availableWidth.value < 700 ? 'expanded' : 'dock' }
  }
  function clearBranchDraft() { branchDraft.value = { ...branchDraft.value, prompt: '' } }
  function getBranchDrafts() {
    return Object.entries(drafts.value).filter(([key, draft]) => key.startsWith(`${readerSessionId}:`) && draft.prompt?.trim())
      .map(([key, draft]) => ({ response: key.slice(readerSessionId.length + 1), prompt: draft.prompt }))
  }
  function clearSessionDrafts() {
    for (const key of Object.keys(drafts.value)) if (key.startsWith(`${readerSessionId}:`)) delete drafts.value[key]
  }
  onBeforeUnmount(persistReader)
  return { readerState, activeResponse, readerResponses, branchDraft, readerDirty, openReader, clearBranchDraft, persistReader, getBranchDrafts, clearSessionDrafts }
}
