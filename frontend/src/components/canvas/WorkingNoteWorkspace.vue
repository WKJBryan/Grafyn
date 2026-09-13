<template>
  <section
    class="working-note-workspace"
    aria-label="Session working note"
  >
    <div class="working-note-actions">
      <button
        :disabled="busy || loading"
        @click="refreshTranscript"
      >
        {{ metadata?.note ? 'Refresh transcript' : 'Create working note' }}
      </button>
      <button
        :disabled="busy || loading || !metadata?.note"
        @click="saveCopy"
      >
        Save a copy
      </button>
      <button
        :disabled="busy || loading"
        @click="reload"
      >
        Reload
      </button>
      <span v-if="dirty">Unsaved changes</span>
    </div>
    <p
      v-if="error"
      class="working-note-error"
      role="alert"
    >
      {{ error }}
    </p>
    <p
      v-else-if="metadata?.managed_conflict"
      class="working-note-error"
      role="alert"
    >
      The saved transcript was edited. Your writing is preserved; review the transcript before refreshing it.
    </p>
    <p v-if="loading">
      Loading working note…
    </p>
    <template v-else-if="metadata?.note">
      <p class="working-note-hint">
        Write your synthesis outside the transcript markers. Refresh updates the transcript and preserves your writing.
      </p>
      <NoteEditor
        ref="editor"
        :note="metadata.note"
        content-only
        :save-handler="saveContent"
        @dirty-change="setDirty"
      />
    </template>
    <p
      v-else-if="metadata?.missing"
      class="working-note-hint"
    >
      The linked note is missing. Create a working note to restore the session's writing space.
    </p>
    <p
      v-else-if="!loading && !error"
      class="working-note-hint"
    >
      Create one working note for this session. Add your conclusions and keep the conversation transcript alongside them.
    </p>
    <UnsavedChangesDialog ref="unsavedDialog" />
  </section>
</template>
<script setup>
import { nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { canvas as canvasApi } from '@/api/client'
import NoteEditor from '@/components/NoteEditor.vue'
import UnsavedChangesDialog from '@/components/UnsavedChangesDialog.vue'

const props = defineProps({ sessionId: { type: String, required: true } })
const emit = defineEmits(['saved', 'dirty-change', 'loaded'])
const metadata = ref(null)
const editor = ref(null)
const unsavedDialog = ref(null)
const dirty = ref(false)
const busy = ref(false)
const loading = ref(false)
const error = ref('')
const drafts = new Map()
let requestVersion = 0
let loadedSessionId = null
let copyRequestId = null
function setDirty(value) { dirty.value = value; emit('dirty-change', value) }
function errorMessage(failure) {
  const message = String(failure.message || failure)
  if (message.includes('working_note_revision_conflict')) return 'This note changed elsewhere. Your draft is still here. Reload to review the saved version before trying again.'
  if (message.includes('working_note_vault_changed')) return 'The vault changed. Your draft is still here. Return to its original vault before saving, or reload the current vault.'
  if (message.includes('working_note_managed_region_changed')) return 'The transcript markers or transcript were edited. Restore that section before refreshing; your draft is still here.'
  return message
}
function rememberDraft() {
  if (loadedSessionId && (dirty.value || editor.value?.isDirty) && metadata.value?.note) drafts.set(loadedSessionId, { metadata: metadata.value, content: editor.value?.getDraft().content })
}
async function load() {
  const version = ++requestVersion
  const id = props.sessionId
  loading.value = true
  error.value = ''
  try {
    const result = await canvasApi.getWorkingNote(id)
    if (version !== requestVersion || id !== props.sessionId) return
    metadata.value = result
    loadedSessionId = id
    emit('loaded', result)
  } catch (failure) {
    if (version === requestVersion) error.value = errorMessage(failure)
  } finally {
    if (version === requestVersion) loading.value = false
  }
}
watch(() => props.sessionId, async id => {
  rememberDraft()
  metadata.value = null
  emit('loaded', null)
  setDirty(false)
  copyRequestId = null
  const cached = drafts.get(id)
  if (cached) {
    ++requestVersion
    loading.value = false
    error.value = ''
    metadata.value = cached.metadata
    emit('loaded', cached.metadata)
    loadedSessionId = id
    await nextTick()
    editor.value?.setContent(cached.content)
  } else await load()
}, { immediate: true })

async function saveContent(_id, data) {
  if (busy.value || !metadata.value) return false
  busy.value = true
  error.value = ''
  const id = props.sessionId
  try {
    const result = await canvasApi.saveWorkingNote(id, { content: data.content, expectedRevision: metadata.value.revision, expectedVault: metadata.value.vault_key })
    if (id !== props.sessionId) return false
    metadata.value = { ...metadata.value, revision: result.revision, note: { ...metadata.value.note, content: data.content } }
    drafts.delete(id)
    emit('saved', result)
    return true
  } catch (failure) {
    if (id === props.sessionId) error.value = errorMessage(failure)
    return false
  } finally { busy.value = false }
}
async function save() { return editor.value ? editor.value.save() : !dirty.value }
async function guardLeave() {
  if (!dirty.value && !editor.value?.isDirty) return true
  const choice = await unsavedDialog.value.ask()
  if (choice === 'stay') return false
  if (choice === 'save') return save()
  editor.value?.discardDraft()
  drafts.delete(props.sessionId)
  setDirty(false)
  return true
}
async function reload() {
  if (!await guardLeave()) return false
  await load()
  return !error.value
}
async function exportNote(mode) {
  if (busy.value || loading.value || !await guardLeave()) return false
  busy.value = true
  error.value = ''
  const id = props.sessionId
  try {
    if (!metadata.value) return false
    if (mode === 'save_copy' && !copyRequestId) copyRequestId = crypto.randomUUID()
    const result = await canvasApi.exportToNote(id, {
      mode, expected_revision: metadata.value.revision, expected_vault: metadata.value.vault_key,
      request_id: mode === 'save_copy' ? copyRequestId : undefined
    })
    if (id !== props.sessionId) return false
    copyRequestId = null
    emit('saved', result)
    await load()
    return true
  } catch (failure) {
    if (id === props.sessionId) error.value = errorMessage(failure)
    return false
  } finally { busy.value = false }
}
async function refreshTranscript() { return exportNote('update') }
async function saveCopy() { return exportNote('save_copy') }
async function insertText(text) {
  if (!text?.trim()) return false
  if (!metadata.value?.note && !await refreshTranscript()) return false
  await nextTick()
  const content = editor.value?.getDraft().content || metadata.value.note.content || ''
  editor.value?.setContent(`${content.trimEnd()}\n\n${text.trim()}\n`)
  return true
}
function containsText(text) {
  return (editor.value?.getDraft().content || metadata.value?.note?.content || '').includes(text)
}
onBeforeUnmount(() => { rememberDraft(); ++requestVersion })
defineExpose({ save, guardLeave, insertText, containsText, dirty, reload })
</script>
<style scoped>
.working-note-workspace { display: flex; flex-direction: column; flex: 1; min-height: 0; }
.working-note-actions { display: flex; flex-wrap: wrap; gap: 8px; padding: 12px; align-items: center; }
.working-note-actions button { padding: 7px 10px; background: var(--bg-primary); color: var(--text-primary); border: 1px solid var(--border-default); border-radius: 5px; cursor: pointer; }
.working-note-actions button:disabled { opacity: .45; cursor: default; }
.working-note-hint, .working-note-error { font-size: 12px; padding: 0 12px; }
.working-note-error { color: var(--accent-red); overflow-wrap: anywhere; }
.working-note-workspace :deep(.note-editor) { min-height: 0; flex: 1; }
</style>
