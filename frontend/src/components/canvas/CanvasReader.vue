<template>
  <aside
    v-show="state.mode !== 'closed'"
    ref="panel"
    class="canvas-reader"
    :class="{ expanded: state.mode === 'expanded' }"
    :style="state.mode === 'dock' ? { width: `${state.width}px` } : {}"
    aria-label="Reading workspace"
  >
    <div
      v-if="state.mode === 'dock'"
      class="reader-resize"
      role="separator"
      aria-label="Resize reading workspace"
      aria-orientation="vertical"
      :aria-valuenow="state.width"
      tabindex="0"
      @mousedown.prevent="startResize"
      @keydown.left.prevent="setWidth(state.width + 20)"
      @keydown.right.prevent="setWidth(state.width - 20)"
    />
    <header class="reader-header">
      <strong>Reading workspace</strong>
      <button @click="setMode(state.mode === 'dock' ? 'expanded' : 'dock')">
        {{ state.mode === 'dock' ? 'Expand' : 'Dock' }}
      </button>
      <button
        aria-label="Close reading workspace"
        @click="setMode('closed')"
      >
        Close
      </button>
    </header>
    <nav
      class="reader-tabs"
      aria-label="Reading workspace tabs"
    >
      <button
        :aria-pressed="state.tab === 'read'"
        :disabled="!activeResponse"
        @click="setTab('read')"
      >
        Read
      </button>
      <button
        :aria-pressed="state.tab === 'compare'"
        :disabled="responses.length !== 2"
        @click="setTab('compare')"
      >
        Compare ({{ responses.length }})
      </button>
      <button
        :aria-pressed="state.tab === 'branch'"
        :disabled="activeResponse?.response.status !== 'completed'"
        @click="setTab('branch')"
      >
        Branch
      </button>
      <button
        :aria-pressed="state.tab === 'note'"
        @click="setTab('note')"
      >
        Working note
      </button>
    </nav>
    <div
      v-show="state.tab !== 'note'"
      class="reader-body"
    >
      <div
        class="reader-responses"
        :class="{ comparing: state.tab === 'compare' }"
      >
        <section
          v-for="node in visibleResponses"
          :key="responseKey(node)"
          class="reader-response"
        >
          <h3>{{ node.response.model_name || node.modelId }}{{ node.synthesisSources?.length ? " · Synthesis draft" : "" }}</h3>
          <p
            v-if="node.prompt"
            class="reader-question"
          >
            {{ node.prompt }}
          </p>
          <div
            :ref="element => setScrollElement(node, element)"
            class="reader-markdown"
            tabindex="0"
            :aria-label="`Response from ${node.response.model_name || node.modelId}`"
            @scroll="saveScroll(node, $event)"
          >
            <div v-if="node.response.status === 'error'">
              {{ node.response.error_message || 'Response failed' }}
            </div>
            <div
              v-else
              v-html="renderedResponses[responseKey(node)]"
            />
          </div>
          <button
            v-if="node.response.status === 'completed'"
            class="reader-insert"
            @click="$emit('insert-response', node)"
          >
            Insert into working note
          </button>
        </section>
      </div>
      <slot
        name="context"
        :active-response="activeResponse"
      />
      <div
        v-show="state.tab === 'branch'"
        class="reader-composer"
      >
        <label for="reader-branch-prompt">Continue from {{ activeResponse?.response.model_name || activeResponse?.modelId }}</label>
        <textarea
          id="reader-branch-prompt"
          :value="draft.prompt"
          rows="4"
          placeholder="Ask a follow-up question…"
          @input="updateDraft({ prompt: $event.target.value })"
        />
        <slot
          name="branch-options"
          :active-response="activeResponse"
          :draft="draft"
          :update-draft="updateDraft"
          :submit="submitBranch"
        >
          <p>Model: {{ activeResponse?.modelId }} · inherits this response's runtime</p>
          <label>Conversation context
            <select
              :value="draft.contextMode"
              @change="updateDraft({ contextMode: $event.target.value })"
            >
              <option value="full_history">Full conversation</option>
              <option value="parent_only">Parent response only</option>
              <option value="none">None</option>
            </select>
          </label>
          <button
            :disabled="!draft.prompt?.trim() || activeResponse?.response.status !== 'completed'"
            @click="submitBranch"
          >
            Send branch
          </button>
        </slot>
      </div>
    </div>
    <div
      v-show="state.tab === 'note'"
      class="reader-note"
    >
      <slot
        name="working-note"
        :selected-responses="responses"
      />
    </div>
    <footer class="reader-footer">
      <button
        :disabled="!responses.length || responses.some(node => node.response.status !== 'completed')"
        @click="$emit('draft-synthesis', responses)"
      >
        Draft synthesis from selection
      </button>
      <span>{{ responses.length }} selected</span>
    </footer>
  </aside>
</template>

<script setup>
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { renderMarkdown } from '@/utils/markdown'
import { readerWidth, responseKey } from './readerState'

const props = defineProps({
  state: { type: Object, required: true },
  activeResponse: { type: Object, default: null },
  responses: { type: Array, default: () => [] },
  draft: { type: Object, required: true },
  availableWidth: { type: Number, default: 1280 }
})
const emit = defineEmits(['update:state', 'update:draft', 'branch', 'insert-response', 'draft-synthesis'])
const panel = ref(null)
const scrollElements = new Map()
const visibleResponses = computed(() => props.state.tab === 'compare' ? props.responses : props.activeResponse ? [props.activeResponse] : [])
const renderedResponses = computed(() => Object.fromEntries(visibleResponses.value.map(node => [responseKey(node), renderMarkdown(node.response.content || '')])))
function patchState(patch) { emit('update:state', { ...props.state, ...patch }) }
function updateDraft(patch) { emit('update:draft', { ...props.draft, ...patch }) }
function setMode(mode) { patchState({ mode: mode === 'dock' && props.availableWidth < 700 ? 'expanded' : mode }) }
function setTab(tab) { patchState({ tab, ...(tab === 'compare' ? { mode: 'expanded' } : {}) }) }
function setWidth(width) { patchState({ width: readerWidth(width, props.availableWidth) }) }
function setScrollElement(node, element) {
  if (element) scrollElements.set(responseKey(node), element)
  else scrollElements.delete(responseKey(node))
}
function restoreScroll() {
  for (const [key, element] of scrollElements) element.scrollTop = props.state.scroll_positions[key] || 0
}
function saveScroll(node, event) {
  patchState({ scroll_positions: { ...props.state.scroll_positions, [responseKey(node)]: event.target.scrollTop } })
}
watch(() => [props.state.mode, props.state.tab, props.activeResponse?.tileId, props.activeResponse?.modelId], async () => {
  await nextTick()
  restoreScroll()
}, { immediate: true })
watch(() => props.availableWidth, width => {
  patchState({ width: readerWidth(props.state.width, width), ...(width < 700 && props.state.mode === 'dock' ? { mode: 'expanded' } : {}) })
})
function submitBranch() {
  if (!props.draft.prompt?.trim() || props.activeResponse?.response.status !== 'completed') return
  emit('branch', props.activeResponse.tileId, props.activeResponse.modelId, props.draft.prompt.trim(), props.draft.contextMode || 'full_history', props.draft.models?.length ? props.draft.models : [props.activeResponse.modelId])
}
let stopResize = null
function startResize(event) {
  stopResize?.()
  const origin = event.clientX
  const width = props.state.width
  const move = next => setWidth(width + origin - next.clientX)
  stopResize = () => {
    document.removeEventListener('mousemove', move)
    document.removeEventListener('mouseup', stopResize)
    stopResize = null
  }
  document.addEventListener('mousemove', move)
  document.addEventListener('mouseup', stopResize)
}
onBeforeUnmount(() => stopResize?.())
</script>

<style scoped>
.canvas-reader { position: absolute; right: 0; top: var(--canvas-toolbar-height, 52px); bottom: 0; z-index: 50; display: flex; flex-direction: column; background: var(--bg-secondary); color: var(--text-primary); border-left: 1px solid var(--border-color); box-shadow: -8px 0 28px #0002; min-width: 0; }
.canvas-reader.expanded { left: 24px; right: 24px; top: 24px; bottom: 24px; z-index: 80; border: 1px solid var(--border-color); border-radius: 12px; }
.reader-header, .reader-tabs, .reader-footer { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; padding: 12px; flex-shrink: 0; }
.reader-header strong { margin-right: auto; }
button, select, textarea { color: var(--text-primary); background: var(--bg-primary); border: 1px solid var(--border-color); border-radius: 5px; padding: 7px 10px; font: inherit; }
button { cursor: pointer; } button:disabled { opacity: .45; cursor: default; }
button[aria-pressed='true'] { border-color: var(--accent-primary); color: var(--accent-primary); }
.reader-resize { position: absolute; top: 0; bottom: 0; left: -5px; width: 10px; cursor: ew-resize; }
.reader-resize:focus-visible { outline: 2px solid var(--accent-primary); }
.reader-body, .reader-note { flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: auto; }
.reader-responses { flex: 1; display: flex; min-height: 120px; overflow: hidden; }
.reader-response { display: flex; flex-direction: column; flex: 1; min-width: 0; padding: 0 18px; }
.comparing .reader-response + .reader-response { border-left: 1px solid var(--border-color); }
h3 { font-size: 14px; margin: 10px 0; overflow-wrap: anywhere; }
.reader-question { font-size: 12px; color: var(--text-secondary); margin: 0 0 8px; max-height: 70px; overflow: auto; white-space: pre-wrap; }
.reader-markdown { flex: 1; min-height: 0; overflow: auto; font-size: 15px; line-height: 1.65; overflow-wrap: anywhere; user-select: text; }
.reader-markdown :deep(pre) { overflow-x: auto; padding: 12px; background: var(--bg-primary); white-space: pre; }
.reader-markdown :deep(table) { display: block; width: 100%; overflow-x: auto; border-collapse: collapse; }
.reader-markdown :deep(td), .reader-markdown :deep(th) { border: 1px solid var(--border-color); padding: 6px 10px; }
.reader-markdown :deep(img) { max-width: 100%; }
.reader-insert { align-self: flex-start; margin: 10px 0; }
.reader-composer { padding: 12px 18px; border-top: 1px solid var(--border-color); max-height: 50%; overflow: auto; }
.reader-composer label { display: block; margin-bottom: 8px; font-size: 13px; }
textarea { width: 100%; box-sizing: border-box; resize: vertical; min-height: 80px; }
.reader-footer { border-top: 1px solid var(--border-color); font-size: 12px; }
@media (max-width: 700px) { .canvas-reader.expanded { inset: 8px; } .reader-responses.comparing { flex-direction: column; } .comparing .reader-response { min-height: 140px; } }
</style>
