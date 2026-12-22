<template>
  <div class="home-view">
    <!-- A vault switch closes the open note, so no text may be typed behind Settings -->
    <div
      class="app-container"
      :inert="showSettingsModal"
    >
      <!-- Header -->
      <header class="app-header">
        <div class="header-left">
          <div class="logo-wrapper">
            <img
              :src="grafynLogo"
              alt="Grafyn"
              class="logo-icon"
              width="24"
              height="24"
            >
            <h1 class="logo">
              Grafyn
            </h1>
          </div>
        </div>
        <div class="header-center">
          <SearchBar
            data-guide="search-bar"
            @select="handleNoteSelect"
          />
        </div>
        <div class="header-right">
          <div class="action-buttons">
            <router-link
              to="/canvas"
              class="btn btn-secondary"
              title="Multi-LLM Canvas"
            >
              Canvas
            </router-link>
            <router-link
              to="/twin"
              class="btn btn-secondary"
              title="Open the Twin Workspace"
            >
              Twin
            </router-link>
            <button
              class="btn btn-ghost"
              title="Settings"
              data-guide="settings-btn"
              @click="showSettingsModal = true"
            >
              ⚙️
            </button>
            <button
              class="btn btn-primary"
              data-guide="new-note-btn"
              @click="handleNewNote"
            >
              + New Note
            </button>
          </div>
        </div>
      </header>

      <!-- Main Content -->
      <div class="app-main">
        <!-- Left Sidebar: Navigation & Tags -->
        <aside
          class="sidebar-left"
          data-guide="sidebar-left"
        >
          <TreeNav 
            :notes="filteredNotes" 
            :selected-id="selectedNoteId"
            @select="handleNoteSelect"
          />
          <div class="sidebar-section">
            <TagTree 
              :key="vaultKey"
              :tags="allTags" 
              @filter="handleTagFilter" 
            />
          </div>
        </aside>

        <!-- Center: Graph (Always Visible) -->
        <main class="main-content">
          <div
            v-if="notes.length === 0 && !isSetupMode"
            class="empty-state-banner"
          >
            <div class="empty-state-content">
              <h2>Welcome to Grafyn</h2>
              <p>Your knowledge graph is empty. Create your first note to get started.</p>
              <button
                class="btn btn-primary"
                @click="handleNewNote"
              >
                + Create Your First Note
              </button>
            </div>
          </div>
          <div
            class="full-graph-container"
            data-guide="graph-view"
          >
            <GraphView
              :refresh-key="graphRefreshKey"
              @node-click="handleNoteSelect"
            />
          </div>
          
          <!-- Editor Panel (Overlay) -->
          <div
            v-if="selectedNote"
            class="editor-panel-overlay"
          >
            <div class="editor-panel">
              <div class="editor-panel-header">
                <div class="editor-panel-title">
                  {{ selectedNote.title || 'Untitled note' }}
                </div>
                <button
                  class="close-btn"
                  @click="handleCloseNote"
                >
                  ×
                </button>
              </div>
              <NoteEditor
                ref="noteEditor"
                :note="selectedNote"
                :saving="isSaving"
                @save="handleSaveNote"
                @delete="handleDeleteNote"
                @navigate="handleWikilink"
                @distill-success="reloadNotes()"
              />
            </div>
          </div>
        </main>

        <!-- Right Sidebar: Info, Graph, Backlinks -->
        <aside class="sidebar-right">
          <div
            v-if="!selectedNoteId"
            class="sidebar-section"
          >
            <LinkSuggestionInbox @navigate="handleNoteSelect" />
          </div>


          <div
            v-if="selectedNoteId"
            class="sidebar-section"
          >
            <div class="section-title">
              Backlinks
            </div>
            <BacklinksPanel
              :note-id="selectedNoteId"
              @navigate="handleNoteSelect"
            />
          </div>

          <div
            v-if="contradictions.length > 0"
            class="sidebar-section"
          >
            <div class="section-title warning-title">
              Contradictions
              <span class="contradiction-count">{{ contradictions.length }}</span>
            </div>
            <div class="contradictions-list">
              <div
                v-for="c in contradictions"
                :key="c.note_id"
                class="contradiction-item"
                @click="handleNoteSelect(c.note_id)"
              >
                <div class="contradiction-title">
                  {{ c.title }}
                </div>
                <div class="contradiction-detail">
                  {{ c.details }}
                </div>
              </div>
            </div>
          </div>
        </aside>
      </div>
    </div>

    <!-- Feedback Modal -->
    <FeedbackModal
      v-if="showFeedbackModal"
      @close="showFeedbackModal = false"
      @submitted="handleFeedbackSubmitted"
    />

    <!-- Settings Modal -->
    <SettingsModal
      v-model="showSettingsModal"
      :is-setup="isSetupMode"
      :before-vault-switch="canLeaveNote"
      @saved="handleSettingsSaved"
      @setup-complete="handleSetupComplete"
      @open-feedback="handleOpenFeedback"
    />

    <!-- Delete Confirmation Dialog -->
    <ConfirmDialog
      :visible="showDeleteConfirm"
      title="Delete Note"
      message="Are you sure you want to delete this note? This cannot be undone."
      confirm-label="Delete"
      cancel-label="Cancel"
      variant="danger"
      @confirm="confirmDeleteNote"
      @cancel="showDeleteConfirm = false"
    />
  </div>
</template>

<script setup>
import { ref, watch, onMounted, onBeforeUnmount, computed } from 'vue'
import { onBeforeRouteLeave } from 'vue-router'
import { graph as graphApi, notes as notesApi, retrieval, settings as settingsApi, isDesktopApp } from '../api/client'
import { useBootStore } from '../stores/boot'
import SearchBar from '../components/SearchBar.vue'
import NoteEditor from '../components/NoteEditor.vue'
import BacklinksPanel from '../components/BacklinksPanel.vue'
import TreeNav from '../components/TreeNav.vue'
import TagTree from '../components/TagTree.vue'
import GraphView from '../components/GraphView.vue'
import LinkSuggestionInbox from '../components/LinkSuggestionInbox.vue'
import FeedbackModal from '../components/FeedbackModal.vue'
import SettingsModal from '../components/SettingsModal.vue'
import ConfirmDialog from '../components/ConfirmDialog.vue'
import { useToast } from '../composables/useToast'
import grafynLogo from '../assets/grafyn-logo.png'

const boot = useBootStore()
const notes = ref([])
const selectedNoteId = ref(null)
const selectedNote = ref(null)
const noteEditor = ref(null)
const isSaving = ref(false)
const toast = useToast()
const selectedTags = ref([])
const showDeleteConfirm = ref(false)
const pendingDeleteId = ref(null)
const showFeedbackModal = ref(false)
const showSettingsModal = ref(false)
const isSetupMode = ref(false)
const isDesktop = isDesktopApp()
const contradictions = ref([])
const graphRefreshKey = ref(0)
const vaultKey = ref(0)
let selectedNoteRequestId = 0

// One entry per use: TagTree counts them
const allTags = computed(() => notes.value.flatMap(note => note.tags || []).sort())

// Extract unique root topics (first part of tags before /)
// Filter notes based on selected tags
const filteredNotes = computed(() => {
  if (selectedTags.value.length === 0) return notes.value
  
  return notes.value.filter(note => {
    // Check if note has ANY of the selected tags (or children of them)
    // In a real app, this might be ALL or ANY depending on preference
    if (!note.tags) return false
    
    return selectedTags.value.some(selectedTag => {
      return note.tags.some(noteTag => 
        noteTag === selectedTag || noteTag.startsWith(selectedTag + '/')
      )
    })
  })
})

function handleTagFilter(tags) {
  selectedTags.value = tags
}

// Load contradictions when selected note changes (debounced to avoid hammering API during rapid navigation)
let contradictionTimer = null
watch(selectedNoteId, (newId) => {
  clearTimeout(contradictionTimer)
  contradictions.value = []
  if (newId) {
    contradictionTimer = setTimeout(async () => {
      try {
        const data = await retrieval.contradictions(newId)
        if (selectedNoteId.value !== newId) return
        contradictions.value = data
      } catch {
        // Contradiction check is optional
      }
    }, 300)
  }
})
onBeforeUnmount(() => clearTimeout(contradictionTimer))

// Open feedback modal from Settings
function handleOpenFeedback() {
  showFeedbackModal.value = true
}

// Check for first-run setup (desktop only)
async function checkSetup() {
  if (!isDesktop) return

  try {
    const status = await settingsApi.getStatus()
    if (status && status.needs_setup) {
      isSetupMode.value = true
      showSettingsModal.value = true
    }
  } catch (e) {
    console.error('Failed to check setup status:', e)
  }
}

// Load notes on mount
onMounted(async () => {
  // Check if setup is needed (desktop only)
  await checkSetup()

  if (!isSetupMode.value) {
    await loadNotes()
  }
})

async function loadNotes() {
  try {
    const data = await notesApi.list()
    notes.value = data
    graphRefreshKey.value++
  } catch (error) {
    console.error('Failed to load notes:', error)
    toast.error(`Failed to load notes: ${error.message}`)
  }
}

// Picks up edits made in other programs; the open note stays as it is
let isSyncing = false
async function syncOnFocus() {
  if (isSyncing || !boot.ready || isSetupMode.value) return
  isSyncing = true
  try {
    await graphApi.rebuild()
    notes.value = await notesApi.list()
    graphRefreshKey.value++
  } catch (error) {
    console.error('Failed to sync the vault on focus:', error)
  } finally {
    isSyncing = false
  }
}

window.addEventListener('focus', syncOnFocus)
onBeforeUnmount(() => window.removeEventListener('focus', syncOnFocus))

// Desktop confirm() is replaced by the dialog plugin and returns a promise
async function canLeaveNote() {
  return !noteEditor.value?.isDirty || confirm('Discard unsaved changes to this note?')
}

// Swaps or closes the open note, dropping its edits: call it only after canLeaveNote
function showNote(note) {
  if (noteEditor.value) noteEditor.value.isDirty = false
  selectedNote.value = note
  selectedNoteId.value = note?.id || null
}

function selectOpenNote() {
  selectedNoteId.value = selectedNote.value?.id || null
}

onBeforeRouteLeave(canLeaveNote)

if (isDesktop) {
  const unlistenClose = import('@tauri-apps/api/window').then(({ getCurrentWindow }) =>
    getCurrentWindow().onCloseRequested(async (event) => {
      if (!(await canLeaveNote())) event.preventDefault()
    })
  )
  onBeforeUnmount(async () => (await unlistenClose)())
}

async function handleNoteSelect(noteId) {
  const editor = noteEditor.value
  const hadEdits = editor?.isDirty
  if (!(await canLeaveNote())) return
  // While the note loads, isDirty means text typed after the user agreed to discard
  if (hadEdits) editor.isDirty = false
  selectedNoteId.value = noteId
  const failed = (await loadSelectedNote()) === false
  if (failed && hadEdits) editor.isDirty = true
}

// Same lookup order as the graph index
function handleWikilink(target) {
  const names = [target, target.split('#')[0]].map(name => name.trim().toLowerCase())
  const notesById = [...notes.value].sort((a, b) => (a.id < b.id ? -1 : 1))
  for (const key of [...names, ...names.map(name => `${name}.md`)]) {
    const note =
      notesById.find(n => n.relative_path?.toLowerCase() === key) ??
      notesById.find(n => n.title.toLowerCase() === key) ??
      notesById.find(n => n.aliases?.some(alias => alias.toLowerCase() === key))
    if (note) return handleNoteSelect(note.id)
  }
  toast.error(`No note named "${target}"`)
}

// Resolves to false when the note could not be loaded. savedId is the note a save just wrote.
async function loadSelectedNote(savedId) {
  const noteId = selectedNoteId.value
  if (!noteId) return

  const requestId = ++selectedNoteRequestId
  const isStale = () => requestId !== selectedNoteRequestId || selectedNoteId.value !== noteId

  try {
    const note = await notesApi.get(noteId)
    if (isStale()) return
    if (noteId !== selectedNote.value?.id) {
      const canLeave = await canLeaveNote()
      if (isStale()) return
      if (canLeave) showNote(note)
      else selectOpenNote()
    } else if (noteId === savedId || !noteEditor.value?.isDirty) {
      selectedNote.value = note
    }
    // Otherwise the edits are based on the version that was open, so their save has to ask
  } catch (error) {
    if (isStale()) return
    console.error('Failed to load note:', error)
    toast.error(`Failed to load note: ${error.message}`)
    selectOpenNote()
    return false
  }
}

async function reloadNotes(savedId) {
  await loadNotes()
  await loadSelectedNote(savedId)
}

async function handleNewNote() {
  if (!(await canLeaveNote())) return
  // Open a blank draft straight away; tags can be added in the editor.
  showNote({
    id: '',
    title: '',
    content: '',
    status: 'draft',
    tags: []
  })
}

const EDITED_FIELDS = ['title', 'content', 'status', 'tags']

async function canOverwriteNote(id, openedNote) {
  const noteOnDisk = await notesApi.get(id)
  const changed = EDITED_FIELDS.some(
    field => JSON.stringify(noteOnDisk[field]) !== JSON.stringify(openedNote[field])
  )
  return !changed || confirm('This note was changed outside the editor since you opened it. Overwrite those changes?')
}

async function handleSaveNote(id, data) {
  const savedNote = selectedNote.value
  let savedId = id
  isSaving.value = true
  try {
    const saveData = {
      ...data,
      title: data.title ?? savedNote.title
    }
    if (id) {
      if (!(await canOverwriteNote(id, savedNote))) return
      await notesApi.update(id, saveData)
    } else {
      const created = await notesApi.create(saveData)
      savedId = created.id
      // Another note may have been opened, or be loading, while this draft was being created
      if (selectedNote.value === savedNote) {
        selectedNote.value = created
        selectedNoteId.value ??= created.id
      }
    }
    await reloadNotes(savedId)
    toast.success('Note saved')
  } catch (error) {
    console.error('Failed to save note:', error)
    toast.error(`Failed to save note: ${error.message}`)
  } finally {
    isSaving.value = false
  }
}

async function handleDeleteNote(id) {
  pendingDeleteId.value = id
  showDeleteConfirm.value = true
}

async function confirmDeleteNote() {
  const id = pendingDeleteId.value
  showDeleteConfirm.value = false
  pendingDeleteId.value = null
  try {
    await notesApi.delete(id)
    // Another note may have been opened, or be loading, while this one was being deleted
    if (selectedNote.value?.id === id) selectedNote.value = null
    if (selectedNoteId.value === id) selectOpenNote()
    await loadNotes()
    toast.success('Note deleted')
  } catch (error) {
    console.error('Failed to delete note:', error)
    toast.error(`Failed to delete note: ${error.message}`)
  }
}

async function handleCloseNote() {
  if (await canLeaveNote()) showNote(null)
}

function handleFeedbackSubmitted() {
  toast.success('Feedback submitted successfully')
}

// A vault switch invalidates any note selection tied to the old vault (the id may not
// exist in the new vault at all), so it is cleared, not just the note list reloaded.
function resetForVaultSwitch() {
  showNote(null)
  selectedTags.value = []
  vaultKey.value++
}

function handleSettingsSaved(changes = {}) {
  console.log('Settings saved')
  if (changes.vaultPathChanged) {
    resetForVaultSwitch()
  }
  // Reload notes in case vault path changed
  loadNotes()
}

function handleSetupComplete() {
  console.log('Setup completed')
  isSetupMode.value = false
  showSettingsModal.value = false
  // First-run setup always establishes/selects a vault, so this is always a vault switch.
  resetForVaultSwitch()
  // Reload notes from new vault location
  loadNotes()
}
</script>

<style scoped>
.home-view {
  width: 100%;
  height: 100vh;
  display: flex;
  flex-direction: column;
}

.app-container {
  display: flex;
  flex-direction: column;
  height: 100%;
}

/* Header */
.app-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 0 var(--spacing-lg);
  background: var(--bg-secondary);
  border-bottom: 1px solid var(--bg-tertiary);
  height: 56px;
  flex: 0 0 auto;
}

.header-left {
  flex: 0 0 250px; /* Match sidebar width */
}

.logo-wrapper {
  display: flex;
  align-items: center;
  gap: var(--spacing-sm);
  cursor: pointer;
  padding: 4px 8px;
  border-radius: var(--radius-md);
  transition: background var(--transition-fast);
}

.logo-wrapper:hover {
  background: var(--bg-hover);
}

.logo-icon {
  color: var(--accent-primary);
}

.logo {
  font-size: 1.25rem;
  font-weight: 700;
  color: var(--text-primary);
  margin: 0;
}

.header-center {
  flex: 1;
  max-width: 600px;
}

.header-right {
  flex: 0 0 280px; /* Match right sidebar width */
  display: flex;
  justify-content: flex-end;
  align-items: center;
}

.action-buttons {
  display: flex;
  align-items: center;
  gap: var(--spacing-sm);
}

/* Main Layout */
.app-main {
  display: flex;
  flex: 1;
  overflow: hidden;
}

.sidebar-left {
  width: 250px;
  background: var(--bg-secondary);
  border-right: 1px solid var(--bg-tertiary);
  overflow-y: auto;
  flex: 0 0 auto;
}

.main-content {
  flex: 1;
  background: var(--bg-primary);
  position: relative;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
}

.sidebar-right {
  width: 280px;
  background: var(--bg-secondary);
  border-left: 1px solid var(--bg-tertiary);
  overflow-y: auto;
  flex: 0 0 auto;
  padding: var(--spacing-md);
}

/* Sidebar Sections */
.sidebar-section {
  margin-bottom: var(--spacing-xl);
}

.section-title {
  font-size: 0.75rem;
  font-weight: 600;
  text-transform: uppercase;
  color: var(--text-muted);
  margin-bottom: var(--spacing-sm);
  letter-spacing: 0.05em;
}

/* Empty State Banner */
.empty-state-banner {
  display: flex;
  align-items: center;
  justify-content: center;
  padding: var(--spacing-xl);
}

.empty-state-content {
  text-align: center;
  max-width: 400px;
}

.empty-state-content h2 {
  color: var(--text-primary);
  margin: 0 0 var(--spacing-sm) 0;
  font-size: 1.5rem;
}

.empty-state-content p {
  color: var(--text-secondary);
  margin: 0 0 var(--spacing-lg) 0;
  line-height: 1.5;
}

/* Full Graph View (Always Visible) */
.full-graph-container {
  flex: 1;
  display: flex;
  flex-direction: column;
  padding: var(--spacing-md);
  height: 100%;
}

/* Editor Panel Overlay */
.editor-panel-overlay {
  position: absolute;
  top: 0;
  right: 0;
  bottom: 0;
  width: 50%;
  max-width: 800px;
  background: var(--bg-primary);
  border-left: 1px solid var(--bg-tertiary);
  box-shadow: -4px 0 16px rgba(0, 0, 0, 0.3);
  display: flex;
  flex-direction: column;
  z-index: 100;
  animation: slideIn 0.3s ease-out;
}

@keyframes slideIn {
  from {
    transform: translateX(100%);
  }
  to {
    transform: translateX(0);
  }
}

.editor-panel {
  flex: 1;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.editor-panel-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: var(--spacing-md);
  border-bottom: 1px solid var(--bg-tertiary);
  background: var(--bg-secondary);
  gap: var(--spacing-md);
}

.editor-panel-header .editor-panel-title {
  flex: 1;
  font-size: 1.25rem;
  font-weight: 600;
  color: var(--text-primary);
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.close-btn {
  background: none;
  border: none;
  font-size: 1.5rem;
  color: var(--text-muted);
  cursor: pointer;
  padding: 0 8px;
  line-height: 1;
  transition: color var(--transition-fast);
}

.close-btn:hover {
  color: var(--text-primary);
}

/* Contradictions Section */
.warning-title {
  display: flex;
  align-items: center;
  gap: var(--spacing-sm);
  color: #f59e0b;
}

.contradiction-count {
  font-size: 0.7rem;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: var(--radius-sm);
  background: rgba(245, 158, 11, 0.1);
  color: #f59e0b;
}

.contradictions-list {
  display: flex;
  flex-direction: column;
  gap: var(--spacing-xs);
}

.contradiction-item {
  padding: var(--spacing-sm);
  border-left: 2px solid #f59e0b;
  border-radius: 0 var(--radius-sm) var(--radius-sm) 0;
  cursor: pointer;
  transition: background var(--transition-fast);
}

.contradiction-item:hover {
  background: var(--bg-hover);
}

.contradiction-title {
  font-size: 0.85rem;
  font-weight: 500;
  color: var(--text-primary);
  margin-bottom: 2px;
}

.contradiction-detail {
  font-size: 0.75rem;
  color: #f59e0b;
  line-height: 1.4;
}

/* Responsive Design */
@media (max-width: 1024px) {
  .editor-panel-overlay {
    width: 70%;
  }
}

@media (max-width: 768px) {
  .editor-panel-overlay {
    width: 100%;
    max-width: none;
  }
}
</style>
