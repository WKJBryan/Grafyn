<template>
  <div
    class="prompt-node"
    :class="{ dragging: isDragging, resizing: isResizing, selected }"
    :style="nodeStyle"
    @mousedown="handleMouseDown"
  >
    <div class="node-header">
      <GIcon
        name="message-square"
        :size="14"
        class="node-icon"
      />
      <span class="node-type">Prompt</span>
      <span
        v-if="isDecision"
        class="decision-badge"
      >
        Decision
      </span>
      <div class="node-actions">
        <button
          class="delete-btn"
          title="Delete prompt"
          @click.stop="$emit('delete', tile.id)"
        >
          <GIcon
            name="x"
            :size="12"
          />
        </button>
      </div>
    </div>

    <div
      class="prompt-details"
      @wheel.stop
    >
      <div
        class="node-content"
        data-selectable-text="true"
        @mousedown.stop
      >
        <p
          class="prompt-text"
          :title="tile.prompt"
        >
          {{ truncatedPrompt }}
        </p>
      </div>

      <div
        v-if="tile.context_notes?.length || approvedTwinRecords.length || candidateTwinRecords.length"
        class="context-summary"
      >
        <div
          v-if="tile.context_notes?.length"
          class="context-row"
        >
          <span class="context-label">Notes</span>
          <span
            v-for="note in tile.context_notes"
            :key="note.id"
            class="context-chip note"
            :title="note.snippet"
          >
            {{ note.title }}
          </span>
        </div>
        <div
          v-if="approvedTwinRecords.length"
          class="context-row"
        >
          <span class="context-label">Approved</span>
          <span
            v-for="record in approvedTwinRecords"
            :key="record.id"
            class="context-chip approved"
            :title="record.content"
          >
            {{ truncateRecord(record.content) }}
          </span>
        </div>
        <div
          v-if="candidateTwinRecords.length"
          class="context-row"
        >
          <span class="context-label">Candidate</span>
          <span
            v-for="record in candidateTwinRecords"
            :key="record.id"
            class="context-chip candidate"
            :title="record.content"
          >
            {{ truncateRecord(record.content) }}
          </span>
        </div>
      </div>

      <div class="lineage-summary">
        <span
          class="lineage-badge"
          :class="{ branch: hasParentLink }"
          :title="lineageTitle"
        >
          {{ lineageLabel }}
        </span>
        <span
          class="context-mode-badge"
          :title="contextModeTitle"
        >
          Context: {{ contextModeLabel }}
        </span>
      </div>
    </div>
    <div class="node-footer">
      <span class="model-count">→ {{ modelCount }} model{{ modelCount !== 1 ? 's' : '' }}</span>
      <span
        v-if="tile.web_search"
        class="web-search-badge"
        title="Live web search used for this prompt"
      >
        <GIcon
          name="globe"
          :size="12"
        />
        <span>Web</span>
      </span>
      <span
        v-if="tile.decision_metadata?.review_date"
        class="review-date"
      >
        {{ tile.decision_metadata.review_date }}
      </span>
      <span class="timestamp">{{ formatTime(tile.created_at) }}</span>
    </div>
    
    <!-- Connection point (right side) - visual indicator for edges -->
    <div class="connection-point out" />

    <!-- Add Model button (+) on right edge -->
    <button
      v-if="hasCompletedResponse"
      type="button"
      class="add-model-btn"
      title="Add more models"
      @pointerdown.stop.prevent
      @mousedown.stop.prevent
      @click.stop="$emit('show-add-model-dialog', { tileId: tile.id })"
    >
      <GIcon
        name="plus"
        :size="14"
      />
    </button>

    <!-- Branch indicator if this is a child prompt -->
    <div
      v-if="hasParentLink"
      class="branch-indicator"
    >
      <GIcon
        name="git-branch"
        :size="14"
      />
    </div>

    <div
      class="resize-handle"
      @mousedown.stop="startResize"
    />
  </div>
</template>

<script setup>
import { ref, computed, onBeforeUnmount } from 'vue'
import GIcon from '@/components/ui/GIcon.vue'
import { cardBounds } from './canvasGeometry'

const MIN_WIDTH = 200
const MIN_HEIGHT = 120

const props = defineProps({
  zoom: { type: Number, default: 1 },
  tile: {
    type: Object,
    required: true
  },
  selected: {
    type: Boolean,
    default: false
  }
})

const emit = defineEmits(['drag', 'delete', 'show-add-model-dialog'])

// Dragging state
const isDragging = ref(false)
const isResizing = ref(false)
const dragStart = ref({ x: 0, y: 0, nodeX: 0, nodeY: 0 })

// Computed
const modelCount = computed(() => Object.keys(props.tile.responses).length)

const hasCompletedResponse = computed(() =>
  Object.values(props.tile.responses).some(r => r.status === 'completed')
)

const approvedTwinRecords = computed(() => props.tile.approved_twin_records || [])
const candidateTwinRecords = computed(() => props.tile.candidate_twin_records || [])
const isDecision = computed(() => props.tile.prompt_type === 'decision')
const hasParentLink = computed(() => Boolean(props.tile.parent_tile_id && props.tile.parent_model_id))
const lineageLabel = computed(() => hasParentLink.value ? 'Branch' : 'Root')
const lineageTitle = computed(() => {
  if (!hasParentLink.value) return 'Root prompt: no canvas parent response'
  return `Branch from ${props.tile.parent_tile_id} / ${props.tile.parent_model_id}`
})
const contextModeLabel = computed(() => formatContextMode(props.tile.context_mode || 'none'))
const contextModeTitle = computed(() => `Prompt context mode: ${contextModeLabel.value}`)

const truncatedPrompt = computed(() => {
  const prompt = props.tile.prompt
  return prompt.length > 100 ? prompt.slice(0, 100) + '...' : prompt
})

const nodeStyle = computed(() => ({
  left: `${props.tile.position.x}px`,
  top: `${props.tile.position.y}px`,
  width: `${cardBounds(props.tile.position, 'prompt').width}px`,
  height: `${cardBounds(props.tile.position, 'prompt').height}px`
}))

// Methods
function formatTime(dateStr) {
  if (!dateStr) return ''
  const date = new Date(dateStr)
  return date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
}

function truncateRecord(content) {
  if (!content) return ''
  return content.length > 44 ? `${content.slice(0, 44)}...` : content
}

function formatContextMode(mode) {
  const labels = {
    none: 'None',
    semantic: 'Semantic',
    knowledge_search: 'Knowledge Search',
    full_history: 'Full History',
    compact: 'Compact',
    twin: 'Twin'
  }
  return labels[mode] || mode
    .split('_')
    .filter(Boolean)
    .map(part => part.charAt(0).toUpperCase() + part.slice(1))
    .join(' ')
}

function handleMouseDown(e) {
  // Ignore clicks on interactive elements
  if (
    e.target.closest('.node-actions') ||
    e.target.closest('.node-content') ||
    e.target.closest('.delete-btn') ||
    e.target.closest('.add-model-btn') ||
    e.target.closest('.resize-handle')
  ) {
    return
  }
  if (e.button !== 0) return

  startDrag(e)
}

function startDrag(e) {
  isDragging.value = true
  dragStart.value = {
    x: e.clientX,
    y: e.clientY,
    nodeX: props.tile.position.x,
    nodeY: props.tile.position.y
  }

  e.preventDefault()
  e.stopPropagation()

  document.addEventListener('mousemove', onDrag)
  document.addEventListener('mouseup', stopDrag)
  document.body.classList.add('tile-dragging')
}

function onDrag(e) {
  if (!isDragging.value) return
  
  const deltaX = (e.clientX - dragStart.value.x) / props.zoom
  const deltaY = (e.clientY - dragStart.value.y) / props.zoom
  
  emit('drag', props.tile.id, {
    x: dragStart.value.nodeX + deltaX,
    y: dragStart.value.nodeY + deltaY,
    width: props.tile.position.width,
    height: props.tile.position.height
  })
}

function stopDrag() {
  isDragging.value = false
  document.removeEventListener('mousemove', onDrag)
  document.removeEventListener('mouseup', stopDrag)
  document.body.classList.remove('tile-dragging')
}

// Tracks the resize listeners registered by the most recent startResize() call so
// onBeforeUnmount can remove them if the component is torn down mid-resize (e.g. a
// canvas reconcile replacing this tile before the user releases the mouse).
let activeResizeListeners = null

function startResize(e) {
  isResizing.value = true
  const startX = e.clientX
  const startY = e.clientY
  const startWidth = props.tile.position.width || MIN_WIDTH
  const startHeight = props.tile.position.height || MIN_HEIGHT

  e.preventDefault()
  e.stopPropagation()

  function onResize(moveEvent) {
    const newWidth = Math.max(MIN_WIDTH, startWidth + (moveEvent.clientX - startX) / props.zoom)
    const newHeight = Math.max(MIN_HEIGHT, startHeight + (moveEvent.clientY - startY) / props.zoom)

    emit('drag', props.tile.id, {
      x: props.tile.position.x,
      y: props.tile.position.y,
      width: newWidth,
      height: newHeight
    })
  }

  function stopResize() {
    isResizing.value = false
    document.removeEventListener('mousemove', onResize)
    document.removeEventListener('mouseup', stopResize)
    activeResizeListeners = null
  }

  document.addEventListener('mousemove', onResize)
  document.addEventListener('mouseup', stopResize)
  activeResizeListeners = { onResize, stopResize }
}

// Cleanup on unmount
onBeforeUnmount(() => {
  document.removeEventListener('mousemove', onDrag)
  document.removeEventListener('mouseup', stopDrag)
  document.body.classList.remove('tile-dragging')

  if (activeResizeListeners) {
    document.removeEventListener('mousemove', activeResizeListeners.onResize)
    document.removeEventListener('mouseup', activeResizeListeners.stopResize)
    activeResizeListeners = null
  }
})
</script>

<style scoped>
.prompt-node {
  box-sizing: border-box;
  position: absolute;
  background: linear-gradient(135deg, var(--bg-secondary) 0%, var(--bg-tertiary) 100%);
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-md);
  display: flex;
  flex-direction: column;
  overflow: visible;
  transition: left 0.5s ease-out, top 0.5s ease-out, box-shadow 0.15s, border-color 0.15s, transform 0.1s;
  user-select: none;
  cursor: grab;
}

.prompt-node:hover {
  box-shadow: var(--shadow-lg);
  z-index: 6;
}

.prompt-node:focus-within {
  z-index: 6;
}

.prompt-node.selected {
  border-color: var(--accent-cyan);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent-cyan) 30%, transparent), 0 6px 20px color-mix(in srgb, var(--accent-primary) 35%, transparent);
}

.prompt-node.dragging {
  cursor: grabbing;
  box-shadow: 0 12px 32px color-mix(in srgb, var(--accent-primary) 40%, transparent);
  z-index: 1000;
  transform: scale(1.02);
}

.prompt-node.resizing {
  user-select: none;
}

.node-header {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  gap: var(--spacing-xs);
  padding: var(--spacing-xs) var(--spacing-sm);
  background: color-mix(in srgb, var(--accent-primary) 15%, transparent);
  border-bottom: 1px solid color-mix(in srgb, var(--accent-primary) 20%, transparent);
}

.node-icon {
  font-size: 1rem;
}

.node-type {
  font-size: 0.6875rem;
  font-weight: 600;
  color: var(--accent-primary);
  text-transform: uppercase;
  letter-spacing: 0.5px;
  flex: 1;
}

.decision-badge {
  padding: 2px 6px;
  border: 1px solid color-mix(in srgb, var(--accent-cyan) 35%, transparent);
  border-radius: var(--radius-sm);
  background: color-mix(in srgb, var(--accent-cyan) 12%, transparent);
  color: var(--accent-cyan);
  font-size: 0.625rem;
  font-weight: 700;
}

.node-actions {
  display: flex;
  gap: 2px;
}

.delete-btn {
  width: 20px;
  height: 20px;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 1rem;
  transition: all 0.15s;
  line-height: 1;
}

.delete-btn:hover {
  background: rgba(248, 113, 113, 0.2);
  color: var(--accent-red);
}

.prompt-details { flex: 1; min-height: 0; overflow: auto; }

.node-content {
  flex: 1;
  padding: var(--spacing-sm);
  min-height: 0;
  cursor: text;
  user-select: text;
}

.prompt-text {
  font-size: 0.8125rem;
  color: var(--text-primary);
  line-height: 1.4;
  margin: 0;
  word-wrap: break-word;
  overflow-wrap: break-word;
  user-select: text;
}

.context-summary {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 0 var(--spacing-sm) var(--spacing-sm);
}

.context-row {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
}

.context-label {
  color: var(--text-muted);
  font-size: 0.625rem;
  font-weight: 700;
  text-transform: uppercase;
}

.context-chip {
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  color: var(--text-secondary);
  font-size: 0.625rem;
  max-width: 160px;
  overflow: hidden;
  padding: 2px 5px;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.context-chip.note {
  background: color-mix(in srgb, var(--accent-cyan) 10%, transparent);
}

.context-chip.approved {
  background: color-mix(in srgb, var(--accent-green) 12%, transparent);
}

.context-chip.candidate {
  background: color-mix(in srgb, var(--accent-yellow) 12%, transparent);
}

.lineage-summary {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px;
  padding: 0 var(--spacing-sm) var(--spacing-xs);
}

.lineage-badge,
.context-mode-badge {
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  color: var(--text-secondary);
  font-size: 0.625rem;
  font-weight: 700;
  line-height: 1;
  padding: 3px 6px;
  white-space: nowrap;
}

.lineage-badge {
  background: color-mix(in srgb, var(--accent-green) 12%, transparent);
  color: var(--accent-green);
}

.lineage-badge.branch {
  background: color-mix(in srgb, var(--accent-primary) 12%, transparent);
  color: var(--accent-primary);
}

.context-mode-badge {
  background: color-mix(in srgb, var(--accent-cyan) 10%, transparent);
  color: var(--text-muted);
}

.node-footer {
  flex-shrink: 0;
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: var(--spacing-xs) var(--spacing-sm);
  border-top: 1px solid var(--border-subtle);
  background: transparent;
  font-size: 0.6875rem;
  color: var(--text-muted);
}

.model-count {
  font-weight: 500;
  color: var(--accent-primary);
}

.web-search-badge {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 0.625rem;
  font-weight: 700;
  color: var(--accent-cyan);
  background: color-mix(in srgb, var(--accent-cyan) 14%, transparent);
  border: 1px solid color-mix(in srgb, var(--accent-cyan) 35%, transparent);
  padding: 2px 6px;
  border-radius: 999px;
  text-transform: uppercase;
  letter-spacing: 0.04em;
  line-height: 1;
}

.review-date {
  color: var(--text-secondary);
  white-space: nowrap;
}

.web-search-icon {
  font-size: 0.6875rem;
  line-height: 1;
}

/* Connection point - visual indicator on right side */
.connection-point {
  position: absolute;
  width: 10px;
  height: 10px;
  background: var(--accent-primary);
  border: 2px solid var(--bg-primary);
  border-radius: 50%;
}

.connection-point.out {
  right: -6px;
  top: 50%;
  transform: translateY(-50%);
}

/* Branch indicator for child prompts */
.branch-indicator {
  position: absolute;
  left: -6px;
  top: 50%;
  transform: translateY(-50%);
  width: 12px;
  height: 12px;
  background: var(--bg-primary);
  border: 2px solid var(--accent-primary);
  border-radius: 50%;
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 0.5rem;
  color: var(--accent-primary);
}

/* Add Model button (+) */
.add-model-btn {
  position: absolute;
  right: -14px;
  top: 25%;
  width: 28px;
  height: 28px;
  border-radius: 50%;
  background: var(--bg-secondary);
  border: 2px solid var(--accent-green);
  color: var(--accent-green);
  font-size: 1.25rem;
  font-weight: bold;
  display: flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: all 0.15s;
  opacity: 0;
  transform: scale(0.8);
  z-index: 5;
  pointer-events: auto;
}

.prompt-node:hover .add-model-btn {
  opacity: 1;
  transform: scale(1);
}

.add-model-btn:hover {
  background: var(--accent-green);
  color: white;
  transform: scale(1.1);
}

.resize-handle {
  position: absolute;
  right: 6px;
  bottom: 6px;
  width: 14px;
  height: 14px;
  border-right: 2px solid color-mix(in srgb, var(--accent-primary) 75%, white);
  border-bottom: 2px solid color-mix(in srgb, var(--accent-primary) 75%, white);
  opacity: 0.7;
  cursor: se-resize;
}

.resize-handle:hover {
  opacity: 1;
}
</style>
