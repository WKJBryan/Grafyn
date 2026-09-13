<template>
  <div
    class="debate-node"
    :class="{ dragging: isDragging, resizing: isResizing, active: isActive, expanded: isExpanded }"
    :style="nodeStyle"
    @mousedown="handleMouseDown"
  >
    <div class="node-header">
      <GIcon
        name="swords"
        :size="16"
        class="node-icon"
      />
      <span class="node-type">Debate</span>
      <span class="mode-badge">{{ debate.debate_mode }}</span>
      <div class="node-actions">
        <button
          class="delete-btn"
          title="Delete debate"
          @click.stop="$emit('delete', debate.id)"
        >
          <GIcon
            name="x"
            :size="12"
          />
        </button>
      </div>
    </div>

    <div
      class="debate-details"
      @wheel.stop
    >
      <div class="node-content">
        <div class="stats">
          <span
            v-if="isDebateStreaming"
            class="live-badge"
          >LIVE</span>
          <span class="stat">{{ displayRounds.length }} round{{ displayRounds.length !== 1 ? 's' : '' }}</span>
          <span class="stat-divider">•</span>
          <span class="stat">{{ debate.participating_models.length }} models</span>
        </div>
      
        <div class="model-list">
          <span
            v-for="model in debate.participating_models"
            :key="model"
            class="model-tag"
          >
            {{ getModelName(model) }}
          </span>
        </div>
      
        <div class="status-row">
          <span
            class="status-badge"
            :class="debate.status"
          >{{ debate.status }}</span>
        </div>
      </div>
    
      <div
        v-if="recapPreview && !isExpanded"
        class="conclusion-preview"
      >
        <div class="conclusion-text recap-text">
          {{ recapPreview }}
        </div>
      </div>
    </div>
    <div class="node-footer">
      <button
        class="expand-btn"
        :disabled="!hasRounds && !isDebateStreaming"
        @click.stop="toggleExpand"
      >
        <template v-if="isExpanded">
          <GIcon
            name="chevron-up"
            :size="14"
          /> Hide
        </template><template v-else>
          <GIcon
            name="swords"
            :size="14"
          /> See Fight
        </template>
      </button>
      <button
        v-if="debate.status !== 'completed'"
        class="continue-btn"
        @click.stop="toggleContinuePrompt"
      >
        Continue
      </button>
      <button
        v-if="debate.recap"
        class="continue-btn reply-btn"
        @click.stop="$emit('reply', debate.id)"
      >
        Reply
      </button>
    </div>

    <!-- Prompt-collection affordance for continuing the debate -->
    <div
      v-if="showContinuePrompt"
      class="continue-overlay"
      @click.stop
    >
      <div class="continue-overlay-header">
        <span class="continue-overlay-title">Continue debate</span>
      </div>
      <textarea
        v-model="continuePromptText"
        class="continue-prompt-input"
        placeholder="What should the models address next?"
        rows="3"
        @keydown.enter.exact.prevent="submitContinuePrompt"
      />
      <div class="continue-overlay-actions">
        <button
          class="continue-prompt-cancel"
          @click.stop="closeContinuePrompt"
        >
          Cancel
        </button>
        <button
          class="continue-prompt-submit"
          :disabled="!continuePromptText.trim()"
          @click.stop="submitContinuePrompt"
        >
          Send
        </button>
      </div>
    </div>

    <!-- Connection points for source tiles (left side) -->
    <div class="connection-point in" />

    <div
      class="resize-handle"
      @mousedown.stop="startResize"
    />
    
    <!-- Expanded view overlay -->
    <div
      v-if="isExpanded"
      class="expanded-overlay"
      @click.stop
      @wheel.stop
    >
      <div class="expanded-header">
        <h4>The fight ({{ displayRounds.length }})</h4>
        <button
          class="close-btn"
          @click.stop="toggleExpand"
        >
          <GIcon
            name="x"
            :size="14"
          />
        </button>
      </div>
      <div
        v-if="debate.recap"
        class="recap-block"
      >
        {{ debate.recap }}
      </div>
      <div class="rounds-container">
        <div
          v-for="(round, index) in displayRounds"
          :key="index"
          class="round-card"
        >
          <div class="round-header">
            Round {{ index + 1 }}
          </div>
          <div class="round-responses">
            <div
              v-for="(response, modelId) in getRoundResponses(round)"
              :key="modelId"
              class="round-response"
            >
              <span class="response-model">{{ getModelName(modelId) }}</span>
              <div
                class="response-content"
                v-html="renderContent(response.content || response)"
              />
              <span
                v-if="formatCost(response.cost_usd)"
                class="response-cost"
              >{{ formatCost(response.cost_usd) }}</span>
            </div>
          </div>
        </div>
        <!-- Show currently streaming round -->
        <div
          v-if="currentStreamingModels && Object.keys(currentStreamingModels).length > 0"
          class="round-card streaming"
        >
          <div class="round-header">
            Round {{ (streamingContent?.currentRound || displayRounds.length + 1) }}
            <span class="live-badge live-badge-sm">LIVE</span>
          </div>
          <div class="round-responses">
            <div
              v-for="(content, modelId) in currentStreamingModels"
              :key="modelId"
              class="round-response"
            >
              <span class="response-model">{{ getModelName(modelId) }}</span>
              <div
                class="response-content"
                v-html="renderContent(content)"
              />
            </div>
          </div>
        </div>
        <div
          v-if="!hasRounds && !isDebateStreaming"
          class="no-rounds"
        >
          No debate rounds yet
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref, computed, onBeforeUnmount } from 'vue'
import { renderMarkdown } from '@/utils/markdown'
import GIcon from '@/components/ui/GIcon.vue'
import { cardBounds } from './canvasGeometry'

const MIN_WIDTH = 280
const MIN_HEIGHT = 200

const props = defineProps({
  zoom: { type: Number, default: 1 },
  debate: {
    type: Object,
    required: true
  },
  isExpanded: {
    type: Boolean,
    default: false
  },
  streamingContent: {
    type: Object,
    default: null
  }
})

const emit = defineEmits(['drag', 'delete', 'expand', 'collapse', 'continue', 'reply'])

// Dragging state
const isDragging = ref(false)
const isResizing = ref(false)
const dragStart = ref({ x: 0, y: 0, nodeX: 0, nodeY: 0 })

// Continue-debate prompt collection state
const showContinuePrompt = ref(false)
const continuePromptText = ref('')

// Computed
const isActive = computed(() => props.debate.status === 'active')

// Whether this debate is currently streaming
const isDebateStreaming = computed(() => props.streamingContent != null)

// Currently streaming model content (for the in-progress round)
const currentStreamingModels = computed(() => {
  if (!props.streamingContent) return null
  return props.streamingContent.models
})

// Merge persisted rounds with completed streaming rounds
const displayRounds = computed(() => {
  const persisted = props.debate.rounds || []
  if (!props.streamingContent?.completedRounds?.length) return persisted

  // Streaming completedRounds that aren't yet persisted
  const persistedCount = persisted.length
  const streamingCompleted = props.streamingContent.completedRounds
    .filter(sr => sr.round_number > persistedCount)
    .map(sr => ({
      round_number: sr.round_number,
      topic: `Round ${sr.round_number}`,
      // Convert { models: { modelId: text } } to responses array format
      responses: Object.entries(sr.models).map(([modelId, content]) => ({
        model_id: modelId,
        model_name: modelId.split('/').pop() || modelId,
        content
      })),
      created_at: new Date().toISOString()
    }))

  return [...persisted, ...streamingCompleted]
})

const hasRounds = computed(() => displayRounds.value.length > 0)

const nodeStyle = computed(() => ({
  left: `${props.debate.position.x}px`,
  top: `${props.debate.position.y}px`,
  width: `${cardBounds(props.debate.position, 'debate').width}px`,
  height: `${cardBounds(props.debate.position, 'debate').height}px`
}))

const recapPreview = computed(() => {
  const recap = props.debate.recap?.trim()
  if (!recap) return null
  const sentences = recap.split(/(?<=[.!?])\s+/)
  return sentences.slice(0, 2).join(' ')
})

// Methods
function toggleExpand() {
  if (props.isExpanded) {
    emit('collapse', props.debate.id)
  } else {
    emit('expand', props.debate.id)
  }
}

function toggleContinuePrompt() {
  showContinuePrompt.value = !showContinuePrompt.value
}

function closeContinuePrompt() {
  showContinuePrompt.value = false
  continuePromptText.value = ''
}

function submitContinuePrompt() {
  const prompt = continuePromptText.value.trim()
  if (!prompt) return

  emit('continue', props.debate.id, prompt)
  closeContinuePrompt()
}

function getModelName(modelId) {
  if (!modelId || typeof modelId !== 'string') return 'Unknown'
  return modelId.split('/').pop() || modelId
}

// Helper to normalize round data structure
function getRoundResponses(round) {
  if (!round) return {}
  // Handle Rust DebateRound: { round_number, topic, responses: Vec<DebateResponse>, created_at }
  if (round.responses && Array.isArray(round.responses)) {
    const result = {}
    for (const resp of round.responses) {
      result[resp.model_id] = resp
    }
    return result
  }
  // Legacy fallback: already a { model_id: content } map (web backend)
  if (typeof round === 'object' && !Array.isArray(round) && !('round_number' in round)) {
    return round
  }
  return {}
}

function renderContent(content) {
  if (!content) return '<em>No content</em>'
  if (typeof content !== 'string') {
    content = JSON.stringify(content)
  }
  return renderMarkdown(content)
}

function formatCost(cost) {
  if (typeof cost !== 'number' || !Number.isFinite(cost) || cost < 0) return null
  if (cost < 0.0001) return '< $0.0001'
  return `$${cost.toFixed(4)}`
}

function handleMouseDown(e) {
  // Ignore clicks on interactive elements
  if (e.target.closest('.node-actions') ||
      e.target.closest('.node-footer') ||
      e.target.closest('.expanded-overlay') ||
      e.target.closest('.continue-overlay') ||
      e.target.closest('.resize-handle') ||
      e.target.closest('button')) {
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
    nodeX: props.debate.position.x,
    nodeY: props.debate.position.y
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
  
  emit('drag', props.debate.id, {
    x: dragStart.value.nodeX + deltaX,
    y: dragStart.value.nodeY + deltaY,
    width: props.debate.position.width,
    height: props.debate.position.height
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
  const startWidth = props.debate.position.width || MIN_WIDTH
  const startHeight = props.debate.position.height || MIN_HEIGHT

  e.preventDefault()
  e.stopPropagation()

  function onResize(moveEvent) {
    const newWidth = Math.max(MIN_WIDTH, startWidth + (moveEvent.clientX - startX) / props.zoom)
    const newHeight = Math.max(MIN_HEIGHT, startHeight + (moveEvent.clientY - startY) / props.zoom)

    emit('drag', props.debate.id, {
      x: props.debate.position.x,
      y: props.debate.position.y,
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
.debate-node {
  box-sizing: border-box;
  position: absolute;
  background: linear-gradient(135deg, var(--bg-secondary) 0%, var(--bg-tertiary) 100%);
  border: 2px solid var(--accent-cyan);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-md);
  display: flex;
  flex-direction: column;
  overflow: visible;  /* Changed from hidden to allow expanded overlay to show */
  transition: left 0.5s ease-out, top 0.5s ease-out, box-shadow 0.15s, border-color 0.15s, transform 0.1s;
  user-select: none;
  cursor: grab;
}

.debate-node.expanded {
  z-index: 50;  /* Bring expanded node above others */
}

.debate-node:hover {
  box-shadow: var(--shadow-lg);
}

.debate-node.active {
  border-color: var(--accent-green);
  box-shadow: 0 4px 16px color-mix(in srgb, var(--accent-green) 30%, transparent);
}

.debate-node.dragging {
  cursor: grabbing;
  box-shadow: 0 12px 32px color-mix(in srgb, var(--accent-cyan) 40%, transparent);
  z-index: 1000;
  transform: scale(1.02);
}

.debate-node.resizing {
  user-select: none;
}

.node-header {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  gap: var(--spacing-xs);
  padding: var(--spacing-xs) var(--spacing-sm);
  background: color-mix(in srgb, var(--accent-cyan) 15%, transparent);
  border-bottom: 1px solid color-mix(in srgb, var(--accent-cyan) 20%, transparent);
}

.node-icon {
  font-size: 1rem;
}

.node-type {
  font-size: 0.6875rem;
  font-weight: 600;
  color: var(--accent-cyan);
  text-transform: uppercase;
  letter-spacing: 0.5px;
}

.mode-badge {
  flex: 1;
  font-size: 0.625rem;
  color: var(--text-muted);
  background: var(--bg-tertiary);
  padding: 2px 6px;
  border-radius: var(--radius-sm);
  text-transform: capitalize;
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
  background: color-mix(in srgb, var(--accent-red) 20%, transparent);
  color: var(--accent-red);
}

.debate-details { flex: 1; min-height: 0; overflow: auto; }

.node-content {
  flex-shrink: 0;
  padding: var(--spacing-sm);
  display: flex;
  flex-direction: column;
  gap: var(--spacing-xs);
}

.stats {
  display: flex;
  align-items: center;
  gap: var(--spacing-xs);
  font-size: 0.6875rem;
  color: var(--text-muted);
}

.stat-divider {
  color: var(--bg-tertiary);
}

.model-list {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
}

.model-tag {
  font-size: 0.625rem;
  background: var(--bg-tertiary);
  padding: 2px 6px;
  border-radius: var(--radius-sm);
  color: var(--text-secondary);
}

.status-row {
  margin-top: auto;
}

/* Conclusion preview */
.conclusion-preview {
  flex: 1;
  padding: var(--spacing-sm);
  background: color-mix(in srgb, var(--accent-cyan) 5%, transparent);
  border-top: 1px solid var(--border-subtle);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.conclusion-label {
  font-size: 0.5625rem;
  color: var(--text-muted);
  text-transform: uppercase;
  letter-spacing: 0.5px;
  margin-bottom: 4px;
  font-weight: 600;
}

.conclusion-text {
  flex: 1;
  font-size: 0.75rem;
  color: var(--text-primary);
  line-height: 1.4;
  overflow-y: auto;
}

.conclusion-text :deep(p) {
  margin: 0 0 var(--spacing-xs) 0;
}

.conclusion-text :deep(p:last-child) {
  margin-bottom: 0;
}

.status-badge {
  font-size: 0.625rem;
  padding: 2px 8px;
  border-radius: var(--radius-sm);
  text-transform: capitalize;
}

.status-badge.active {
  background: color-mix(in srgb, var(--accent-green) 20%, transparent);
  color: var(--accent-green);
}

.status-badge.paused {
  background: color-mix(in srgb, var(--accent-yellow) 20%, transparent);
  color: var(--accent-yellow);
}

.status-badge.completed {
  background: color-mix(in srgb, var(--accent-primary) 20%, transparent);
  color: var(--accent-primary);
}

.node-footer {
  flex-shrink: 0;
  display: flex;
  gap: 4px;
  padding: var(--spacing-xs) var(--spacing-sm);
  border-top: 1px solid var(--border-subtle);
  background: transparent;
}

.expand-btn, .continue-btn {
  flex: 1;
  padding: 4px 8px;
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-muted);
  font-size: 0.6875rem;
  cursor: pointer;
  transition: all 0.15s;
}

.expand-btn:hover:not(:disabled) {
  border-color: var(--accent-cyan);
  color: var(--accent-cyan);
}

.expand-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.continue-btn:hover {
  border-color: var(--accent-green);
  color: var(--accent-green);
  background: color-mix(in srgb, var(--accent-green) 10%, transparent);
}

.recap-block {
  margin: 0 var(--spacing-md) var(--spacing-md);
  padding: var(--spacing-md);
  font-size: 0.875rem;
  line-height: 1.45;
  color: var(--text-primary);
  white-space: pre-wrap;
}

.recap-text {
  white-space: pre-wrap;
}

/* Continue-debate prompt overlay */
.continue-overlay {
  position: absolute;
  left: 0;
  right: -8px;
  bottom: calc(100% + 12px);
  padding: var(--spacing-md);
  background: var(--bg-secondary);
  border: 1px solid var(--border-default, var(--border-subtle));
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-lg);
  z-index: 60;
}

.continue-overlay-header {
  margin-bottom: var(--spacing-xs);
}

.continue-overlay-title {
  font-size: 0.8125rem;
  font-weight: 700;
  color: var(--text-primary);
}

.continue-prompt-input {
  width: 100%;
  box-sizing: border-box;
  resize: vertical;
  padding: var(--spacing-xs);
  font-size: 0.75rem;
  font-family: inherit;
  color: var(--text-primary);
  background: var(--bg-primary);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
}

.continue-overlay-actions {
  display: flex;
  justify-content: flex-end;
  gap: var(--spacing-sm);
  margin-top: var(--spacing-sm);
}

.continue-prompt-cancel,
.continue-prompt-submit {
  padding: 4px 12px;
  border-radius: var(--radius-sm);
  font-size: 0.75rem;
  cursor: pointer;
  transition: all 0.15s;
}

.continue-prompt-cancel {
  background: transparent;
  border: 1px solid var(--border-subtle);
  color: var(--text-muted);
}

.continue-prompt-cancel:hover {
  border-color: var(--text-muted);
}

.continue-prompt-submit {
  background: color-mix(in srgb, var(--accent-green) 20%, transparent);
  border: 1px solid color-mix(in srgb, var(--accent-green) 35%, transparent);
  color: var(--accent-green);
}

.continue-prompt-submit:hover:not(:disabled) {
  background: color-mix(in srgb, var(--accent-green) 28%, transparent);
}

.continue-prompt-submit:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

/* Connection point */
.connection-point {
  position: absolute;
  width: 10px;
  height: 10px;
  background: var(--bg-primary);
  border: 2px solid var(--accent-cyan);
  border-radius: 50%;
}

.connection-point.in {
  left: -6px;
  top: 50%;
  transform: translateY(-50%);
}

.resize-handle {
  position: absolute;
  right: 6px;
  bottom: 6px;
  width: 14px;
  height: 14px;
  border-right: 2px solid color-mix(in srgb, var(--accent-cyan) 75%, white);
  border-bottom: 2px solid color-mix(in srgb, var(--accent-cyan) 75%, white);
  opacity: 0.7;
  cursor: se-resize;
}

.resize-handle:hover {
  opacity: 1;
}

/* Expanded overlay */
.expanded-overlay {
  position: absolute;
  top: 100%;
  left: 0;
  width: 450px;
  max-height: 500px;
  background: var(--bg-secondary);
  border: 2px solid var(--accent-cyan);
  border-radius: var(--radius-md);
  margin-top: var(--spacing-xs);
  box-shadow: 0 8px 32px rgba(0, 0, 0, 0.5);
  z-index: 100;
  display: flex;
  flex-direction: column;
}

.expanded-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: var(--spacing-sm);
  border-bottom: 1px solid var(--border-subtle);
}

.expanded-header h4 {
  margin: 0;
  font-size: 0.875rem;
  color: var(--text-primary);
}

.close-btn {
  width: 24px;
  height: 24px;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  font-size: 1rem;
}

.close-btn:hover {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.rounds-container {
  flex: 1;
  overflow-y: auto;
  padding: var(--spacing-sm);
}

.round-card {
  background: var(--bg-tertiary);
  border-radius: var(--radius-sm);
  margin-bottom: var(--spacing-sm);
  overflow: hidden;
}

.round-header {
  padding: var(--spacing-xs) var(--spacing-sm);
  background: rgba(0, 0, 0, 0.2);
  font-size: 0.75rem;
  font-weight: 600;
  color: var(--text-secondary);
}

.round-responses {
  padding: var(--spacing-sm);
  display: flex;
  flex-direction: column;
  gap: var(--spacing-xs);
}

.round-response {
  background: var(--bg-secondary);
  border-radius: var(--radius-sm);
  padding: var(--spacing-sm);
}

.response-cost {
  display: block;
  margin-top: var(--spacing-xs);
  color: var(--text-secondary);
  font-size: 0.75rem;
}

.response-model {
  font-size: 0.6875rem;
  font-weight: 600;
  color: var(--accent-cyan);
  display: block;
  margin-bottom: var(--spacing-xs);
}

.response-content {
  font-size: 0.8125rem;
  color: var(--text-primary);
  line-height: 1.5;
}

.response-content :deep(p) {
  margin: 0 0 var(--spacing-sm) 0;
}

.response-content :deep(p:last-child) {
  margin-bottom: 0;
}

.response-content :deep(h1),
.response-content :deep(h2),
.response-content :deep(h3),
.response-content :deep(h4),
.response-content :deep(h5),
.response-content :deep(h6) {
  margin: var(--spacing-sm) 0 var(--spacing-xs) 0;
  color: var(--text-primary);
  font-weight: 600;
}

.response-content :deep(h1) { font-size: 1.25rem; }
.response-content :deep(h2) { font-size: 1.1rem; }
.response-content :deep(h3) { font-size: 1rem; }
.response-content :deep(h4) { font-size: 0.9rem; }

.response-content :deep(ul),
.response-content :deep(ol) {
  margin: var(--spacing-xs) 0;
  padding-left: var(--spacing-lg);
}

.response-content :deep(li) {
  margin: 4px 0;
}

.response-content :deep(strong),
.response-content :deep(b) {
  font-weight: 600;
  color: var(--text-primary);
}

.response-content :deep(em),
.response-content :deep(i) {
  font-style: italic;
}

.response-content :deep(code) {
  background: var(--bg-tertiary);
  padding: 2px 4px;
  border-radius: 3px;
  font-family: 'Fira Code', monospace;
  font-size: 0.75rem;
}

.response-content :deep(pre) {
  background: var(--bg-tertiary);
  padding: var(--spacing-sm);
  border-radius: var(--radius-sm);
  overflow-x: auto;
  margin: var(--spacing-xs) 0;
}

.response-content :deep(pre code) {
  background: none;
  padding: 0;
}

.response-content :deep(blockquote) {
  border-left: 3px solid var(--accent-cyan);
  padding-left: var(--spacing-sm);
  margin: var(--spacing-xs) 0;
  color: var(--text-secondary);
  font-style: italic;
}

.no-rounds {
  text-align: center;
  color: var(--text-muted);
  padding: var(--spacing-lg);
  font-size: 0.875rem;
}

/* LIVE badge */
.live-badge {
  font-size: 0.5625rem;
  font-weight: 700;
  color: var(--accent-red, #ef4444);
  background: color-mix(in srgb, var(--accent-red, #ef4444) 15%, transparent);
  padding: 2px 6px;
  border-radius: var(--radius-sm);
  text-transform: uppercase;
  letter-spacing: 0.5px;
  animation: pulse-live 2s ease-in-out infinite;
}

.live-badge-sm {
  font-size: 0.5rem;
  padding: 1px 4px;
  margin-left: var(--spacing-xs);
}

@keyframes pulse-live {
  0%, 100% { opacity: 1; }
  50% { opacity: 0.6; }
}

/* Streaming round card */
.round-card.streaming {
  border: 1px solid color-mix(in srgb, var(--accent-green) 40%, transparent);
  box-shadow: 0 0 8px color-mix(in srgb, var(--accent-green) 15%, transparent);
}
</style>
