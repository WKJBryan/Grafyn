<template>
  <div
    ref="container"
    class="canvas-container"
    :style="{ '--canvas-toolbar-height': `${toolbarHeight}px` }"
  >
    <div
      ref="toolbar"
      class="canvas-toolbar"
      data-guide="canvas-toolbar"
    >
      <div class="toolbar-left">
        <span
          v-if="session"
          class="session-title"
          :title="session.title"
        >{{ session.title }}</span>
        <span
          v-if="session"
          class="toolbar-stats"
          :title="toolbarStatsTitle"
        >
          {{ compactToolbarStats }}
        </span>
        <span
          v-if="workingNoteMetadata?.note?.id"
          class="linked-note-badge"
          title="Working note in the current vault"
        >
          Linked
        </span>
      </div>
      <div class="toolbar-actions">
        <div
          ref="arrangeDropdown"
          class="arrange-dropdown"
        >
          <button
            class="btn btn-secondary btn-sm"
            :disabled="!session || promptTiles.length === 0 || arranging"
            title="Auto-arrange nodes"
            @click="handleAutoArrange"
          >
            <GIcon
              name="layout-grid"
              :size="14"
              class="icon"
            /> Arrange
          </button>
        </div>
        <PinnedNotesPanel data-guide="pinned-notes-btn" :context-revision="settingsRevision" />
        <div
          ref="twinActionsDropdown"
          class="toolbar-dropdown"
        >
          <button
            class="btn btn-secondary btn-sm"
            :disabled="!session"
            title="Twin feedback and export actions"
            @click="showTwinActionsMenu = !showTwinActionsMenu"
          >
            Twin
            <GIcon
              name="chevron-down"
              :size="14"
              class="icon"
            />
          </button>
          <div
            v-if="showTwinActionsMenu"
            class="dropdown-menu twin-actions-menu"
          >
            <div class="dropdown-header">
              Twin Actions
            </div>
            <button
              class="dropdown-item"
              :disabled="!selectedSingleCompleted"
              title="Record that the selected response matches you"
              @click="handleTwinMenuAction(() => handleRecordFeedback('accept'))"
            >
              Matches Me
            </button>
            <button
              class="dropdown-item"
              :disabled="!selectedSingleCompleted"
              title="Record that the selected response does not match you"
              @click="handleTwinMenuAction(() => handleRecordFeedback('reject'))"
            >
              Not Me
            </button>
            <button
              class="dropdown-item"
              :disabled="!selectedSingleCompleted"
              title="Store a correction for the selected response"
              @click="handleTwinMenuAction(handleCorrectResponse)"
            >
              Correct
            </button>
            <button
              class="dropdown-item"
              :disabled="selectedCompletedLLMNodes.length < 2"
              title="Record an explicit ranking using the current selection order"
              @click="handleTwinMenuAction(handleRankSelection)"
            >
              Rank Selection
            </button>
            <button
              class="dropdown-item"
              title="Capture a durable fact, preference, or reasoning record"
              @click="handleTwinMenuAction(handleCaptureInsight)"
            >
              Capture Insight
            </button>
            <button
              class="dropdown-item"
              :disabled="exportingTwin"
              title="Export curated twin records into train/eval/holdout bundles"
              @click="handleTwinMenuAction(handleExportTwinData)"
            >
              {{ exportingTwin ? 'Exporting...' : 'Export Twin Data' }}
            </button>
          </div>
        </div>
        <button
          class="btn btn-secondary btn-sm"
          data-guide="canvas-save-btn"
          :disabled="!session"
          title="Open working note"
          @click="handleSaveAsNote"
        >
          Working note
        </button>
        <span class="toolbar-divider" />
        <button
          class="btn btn-secondary btn-sm"
          title="Actual size"
          @click="resetZoom"
        >
          <GIcon
            name="maximize-2"
            :size="14"
            class="icon"
          /> Actual size
        </button>
        <button
          class="btn btn-secondary btn-sm"
          @click="fitAll"
        >
          Fit all
        </button>
        <button
          class="btn btn-secondary btn-sm"
          :disabled="!selectedNodes.length"
          @click="focusSelected"
        >
          Focus selected
        </button>
        <button
          class="btn btn-secondary btn-sm"
          title="Zoom In"
          @click="zoomIn"
        >
          <GIcon
            name="zoom-in"
            :size="14"
            class="icon"
          />
        </button>
        <button
          class="btn btn-secondary btn-sm"
          title="Zoom Out"
          @click="zoomOut"
        >
          <GIcon
            name="zoom-out"
            :size="14"
            class="icon"
          />
        </button>
        <span class="zoom-level">{{ Math.round(viewport.zoom * 100) }}%</span>
      </div>
    </div>

    <div
      ref="surface"
      class="canvas-surface"
      :style="readerState.mode === 'dock' ? { width: `calc(100% - ${readerState.width}px)` } : {}"
    >
      <div
        class="canvas-content"
        :style="transformStyle"
      >
        <!-- SVG layer for edges -->
        <svg class="edges-layer">
          <!-- Prompt → LLM edges -->
          <path
            v-for="edge in promptToLLMEdges"
            :key="`p2l-${edge.source}-${edge.target}`"
            :d="edge.path"
            class="node-edge prompt-to-llm"
            :style="{ stroke: edge.color }"
          />
          <!-- LLM → Prompt branch edges -->
          <path
            v-for="edge in branchEdges"
            :key="`br-${edge.source}-${edge.target}`"
            :d="edge.path"
            class="node-edge branch-edge"
          />
          <!-- Debate edges -->
          <path
            v-for="edge in debateEdgePaths"
            :key="`db-${edge.source}-${edge.target}`"
            :d="edge.path"
            class="node-edge debate-edge"
          />
        </svg>

        <!-- Prompt Nodes -->
        <PromptNode
          v-for="tile in promptTiles"
          :key="`prompt-${tile.id}`"
          :tile="tile"
          :zoom="viewport.zoom"
          :selected="selectedNodes.includes(`prompt:${tile.id}`)"
          @drag="handlePromptDrag"
          @delete="handleDeletePrompt"
          @show-add-model-dialog="handleShowAddModelDialog"
        />

        <!-- LLM Response Nodes -->
        <LLMNode
          v-for="node in llmNodes"
          :key="`llm-${node.tileId}-${node.modelId}`"
          :tile-id="node.tileId"
          :zoom="viewport.zoom"
          :model-id="node.modelId"
          :response="node.response"
          :prompt-type="node.promptType"
          :decision-episode-id="node.decisionEpisodeId"
          :web-search="node.webSearch"
          :is-streaming="streamingModels.has(`${node.tileId}:${node.modelId}`)"
          :selected="selectedNodes.includes(`llm:${node.tileId}:${node.modelId}`)"
          :available-models="availableModels"
          @drag="handleLLMDrag"
          @branch="handleLLMBranch"
          @read="openReader"
          @select="handleNodeSelect"
          @delete="handleDeleteLLMNode"
          @regenerate="handleRegenerate"
          @follow-up="handleFollowUp"
          @think-harder="handleThinkHarder"
          @decision-feedback="handleDecisionFeedback"
        />

        <!-- Debate Nodes -->
        <DebateNode
          v-for="debate in debates"
          :key="`debate-${debate.id}`"
          :debate="debate"
          :zoom="viewport.zoom"
          :is-expanded="expandedDebates.includes(debate.id)"
          :streaming-content="debateStreamingContent[debate.id] || null"
          @drag="handleDebateDrag"
          @delete="handleDeleteDebate"
          @expand="expandDebate"
          @collapse="collapseDebate"
          @continue="handleDebateContinue"
          @reply="handleDebateReply"
        />
      </div>
    </div>

    <CanvasReader
      v-model:state="readerState"
      v-model:draft="branchDraft"
      :active-response="activeResponse"
      :responses="readerResponses"
      :available-width="availableReaderWidth"
      @branch="handleLLMBranch"
      @draft-synthesis="startSynthesis"
      @insert-response="reviewInsertion"
    >
      <template #working-note="slotProps">
        <slot
          name="working-note"
          v-bind="slotProps"
          :session="session"
        >
          <WorkingNoteWorkspace
            v-if="session"
            ref="workingNoteWorkspace"
            :session-id="session.id"
            @loaded="workingNoteMetadata = $event"
          />
        </slot>
      </template>
      <template #context="slotProps">
        <slot
          name="reader-context"
          v-bind="slotProps"
        >
          <details class="reader-context-details">
            <summary>Inspect request context</summary>
            <ContextReceiptView :receipt="slotProps.activeResponse?.response.context_receipt" />
          </details>
        </slot>
      </template>
      <template #branch-options="slotProps">
        <slot
          name="branch-options"
          v-bind="slotProps"
        >
          <BranchOptions
            v-if="session && readerState.tab === 'branch' && readerState.mode !== 'closed'"
            :active-response="slotProps.activeResponse"
            :draft="slotProps.draft"
            :session-id="session.id"
            :context-revision="contextRevision"
            :models="availableModels"
            :endpoint="ollamaEndpoint"
            :api-available="hasApiKey"
            @update-draft="branchDraft = { ...branchDraft, ...$event }"
            @submit="submitReaderBranch"
          />
        </slot>
      </template>
    </CanvasReader>
    <UnsavedChangesDialog
      ref="branchUnsavedDialog"
      message="Save your unsent branch drafts in the working note before leaving, discard them, or stay here."
    />
    <!-- Minimap -->
    <div
      v-if="session && (promptTiles.length > 0 || llmNodes.length > 0)"
      class="minimap"
      :style="readerState.mode === 'dock' ? { right: `${readerState.width + 16}px` } : {}"
    >
      <div class="minimap-content">
        <!-- Prompt nodes in minimap -->
        <div
          v-for="tile in promptTiles"
          :key="'mini-prompt-' + tile.id"
          class="minimap-node minimap-prompt"
          :style="minimapPromptStyle(tile)"
          @click="panToNode(tile.position)"
        />
        <!-- LLM nodes in minimap -->
        <div
          v-for="node in llmNodes"
          :key="'mini-llm-' + node.tileId + '-' + node.modelId"
          class="minimap-node minimap-llm"
          :style="minimapLLMStyle(node)"
          @click="panToNode(node.response.position)"
        />
        <div
          class="minimap-viewport"
          :style="minimapViewportStyle"
        />
      </div>
    </div>

    <!-- Floating Actions -->
    <div class="canvas-floating-actions">
      <button
        class="btn btn-secondary"
        :disabled="selectedLLMNodes.length !== 2"
        @click="openReader(selectedLLMNodes[0]?.tileId, selectedLLMNodes[0]?.modelId, 'compare')"
      >
        Compare selected
      </button>
      <button
        class="btn btn-secondary"
        :disabled="!session"
        @click="openReader(null, null, 'note')"
      >
        Working note
      </button>
      <button
        class="btn btn-primary"
        :disabled="!session"
        data-guide="canvas-prompt-btn"
        @click="handleNewPromptClick"
      >
        + New Prompt
      </button>
      <button
        class="btn btn-secondary"
        :disabled="selectedLLMNodes.length < 2"
        @click="handleStartDebate"
      >
        Debate ({{ selectedLLMNodes.length }})
      </button>
      <button
        v-if="selectedNodes.length > 0"
        class="btn btn-ghost"
        @click="clearSelection"
      >
        Clear Selection
      </button>
    </div>

    <SynthesisInsertDialog v-if="insertionDraft"
      :content="insertionDraft.content" :sources="insertionDraft.sources"
      @cancel="insertionDraft = null" @insert="insertReviewedDraft"
      @inspect-source="inspectSynthesisSource" />

    <!-- Prompt Dialog -->
    <PromptDialog
      v-if="showPromptDialog"
      :hidden="submittingPrompt"
      :models="availableModels"
      :presets="canvasModelPresets"
      :branch-context="branchContext"
      :session-id="session?.id || ''"
      :context-revision="contextRevision"
      :initial-prompt="initialPrompt"
      :runtime-choice="runtimeChoice"
      :ollama-endpoint="ollamaEndpoint"
      :synthesis-sources="synthesisSources"
      :smart-web-search="smartWebSearch"
      :open-router-configured="hasApiKey"
      :twin-llm-provider="twinLlmProvider"
      :ollama-model="ollamaModel"
      :twin-identity="twinIdentity"
      @submit="handlePromptSubmit"
      @cancel="closeBranchDialog"
      @create-preset="handleCreatePreset"
      @update-preset="handleUpdatePreset"
      @delete-preset="handleDeletePreset"
    />

    <!-- Add Model Dialog -->
    <AddModelDialog
      v-if="showAddModelDialog"
      :models="addModelContext?.models || availableModels"
      :presets="addModelContext?.isLocal ? [] : canvasModelPresets"
      :runtime-provider="addModelContext?.runtimeProvider || 'openrouter'"
      :endpoint="ollamaEndpoint"
      :existing-model-ids="addModelContext?.existingModelIds || []"
      @submit="handleAddModelDialogSubmit"
      @cancel="handleAddModelDialogCancel"
      @create-preset="handleCreatePreset"
      @update-preset="handleUpdatePreset"
      @delete-preset="handleDeletePreset"
    />

    <!-- API Key Required Dialog -->
    <div
      v-if="showApiKeyRequired"
      class="dialog-overlay"
      @click.self="showApiKeyRequired = false"
    >
      <div class="api-key-dialog">
        <div class="dialog-header">
          <h3>🔑 OpenRouter API Key Required</h3>
          <button
            class="close-btn"
            @click="showApiKeyRequired = false"
          >
            &#10005;
          </button>
        </div>
        <div class="dialog-body">
          <p>To use the Multi-LLM Canvas, you need to configure your OpenRouter API key.</p>
          <p class="hint">
            OpenRouter provides access to 100+ AI models including GPT-4, Claude, Gemini, and more.
            <a
              href="https://openrouter.ai/keys"
              target="_blank"
              rel="noopener"
            >Get your API key →</a>
          </p>
          <p class="hint">
            If the Settings input looks blank, check whether a key is already stored securely before assuming Canvas has no key configured.
          </p>
        </div>
        <div class="dialog-footer">
          <button
            class="btn btn-primary"
            @click="showApiKeyRequired = false"
          >
            Close
          </button>
        </div>
      </div>
    </div>

    <!-- Loading Overlay -->
    <div
      v-if="loading"
      class="loading-overlay"
    >
      <div class="spinner" />
      <p>Loading...</p>
    </div>

    <!-- Arranging Overlay -->
    <div
      v-if="arranging"
      class="arranging-overlay"
    >
      <div class="spinner" />
      <p>Arranging nodes...</p>
    </div>

    <!-- Save Toast -->
    <div
      v-if="saveMessage"
      class="save-toast"
      :class="saveMessage.type"
    >
      {{ saveMessage.text }}
    </div>
  </div>
</template>

<script setup>
import { ref, computed, onMounted, onBeforeUnmount, watch, shallowRef } from 'vue'
import { select } from 'd3-selection'
import { zoom as d3Zoom, zoomIdentity } from 'd3-zoom'

import 'd3-transition'
import { useCanvasStore } from '@/stores/canvas'
import { settings as settingsApi, twin as twinApi, isDesktopApp } from '@/api/client'
import { useToast } from '@/composables/useToast'
import PromptNode from './PromptNode.vue'
import LLMNode from './LLMNode.vue'
import DebateNode from './DebateNode.vue'
import SynthesisInsertDialog from './SynthesisInsertDialog.vue'
import ContextReceiptView from './ContextReceiptView.vue'
import BranchOptions from './BranchOptions.vue'
import { rememberedRuntime } from './promptRequest'
import PromptDialog from './PromptDialog.vue'
import AddModelDialog from './AddModelDialog.vue'
import PinnedNotesPanel from './PinnedNotesPanel.vue'
import GIcon from '@/components/ui/GIcon.vue'
import CanvasReader from './CanvasReader.vue'
import { useCanvasReader } from './useCanvasReader'
import WorkingNoteWorkspace from './WorkingNoteWorkspace.vue'
import UnsavedChangesDialog from '@/components/UnsavedChangesDialog.vue'
import { onBeforeRouteLeave, onBeforeRouteUpdate } from 'vue-router'
import { arrangeCanvas, canvasBounds, cardBounds, fitViewport } from './canvasGeometry'

const props = defineProps({
  sessionId: {
    type: String,
    default: null
  }
})

const emit = defineEmits(['session-loaded', 'reader-state-change', 'draft-synthesis', 'insert-response'])

const canvasStore = useCanvasStore()
const toast = useToast()

// Refs
const container = ref(null)
const surface = ref(null)

// Local state
const viewport = ref({ x: 0, y: 0, zoom: 1 })
const selectedNodes = ref([])  // Format: "prompt:{id}", "llm:{tileId}:{modelId}", "debate:{id}"
const showPromptDialog = ref(false)
const submittingPrompt = ref(false)
const exportingTwin = ref(false)
const saveMessage = ref(null)
const branchContext = ref(null)  // { parentTileId, parentModelId, parentContent }
const expandedDebates = ref([])  // IDs of expanded debate nodes
const showAddModelDialog = ref(false)
const addModelContext = ref(null)  // { tileId, existingModelIds, models, isLocal }
const showArrangeMenu = ref(false)
const showTwinActionsMenu = ref(false)
const arranging = ref(false)  // Loading state during arrangement
const arrangeDropdown = ref(null)  // Ref for dropdown element
const twinActionsDropdown = ref(null)
const showApiKeyRequired = ref(false)  // Show API key required dialog
const hasApiKey = ref(true)  // Assume true initially, check on mount
const smartWebSearch = ref(true)  // Smart web search auto-detection (loaded from settings)
const twinLlmProvider = ref('openrouter')
const ollamaModel = ref('')
const configuredApiModel = ref('')
const ollamaEndpoint = ref('http://localhost:11434')
const runtimeChoice = ref(rememberedRuntime({}))
const synthesisSources = ref([])
const insertionDraft = ref(null)
const settingsRevision = ref(0)
let preferencesVersion = 0
let apiStatusVersion = 0
const initialPrompt = ref('')
const twinIdentity = ref({ name: '', role: '' })
const canvasModelPresets = ref([])

// D3 zoom
let zoom = null

// Computed
const session = computed(() => canvasStore.currentSession)
const promptTiles = computed(() => canvasStore.promptTiles)
const debates = computed(() => canvasStore.debates)
const availableModels = computed(() => canvasStore.availableModels)
const compactToolbarStats = computed(() => {
  const parts = [
    formatCount(promptTiles.value.length, 'prompt'),
    formatCount(llmNodes.value.length, 'response'),
    formatCount(debates.value.length, 'debate')
  ]
  const memory = session.value?.working_memory
  if (memory?.summary) {
    parts.push(`Memory · v${memory.version || 1}`)
  }
  return parts.join(' / ')
})
const toolbarStatsTitle = computed(() => {
  const parts = [
    formatCount(promptTiles.value.length, 'prompt', true),
    formatCount(llmNodes.value.length, 'response', true),
    formatCount(debates.value.length, 'debate', true)
  ]
  const memory = session.value?.working_memory
  if (memory?.summary) {
    parts.push(memory.question || memory.summary)
  }
  return parts.join(', ')
})
const loading = computed(() => canvasStore.loading)
const streamingModels = computed(() => canvasStore.streamingModels)
const debateStreamingContent = computed(() => canvasStore.debateStreamingContent)
// Flatten all LLM responses into individual node objects
const llmNodes = computed(() => {
  const nodes = []
  for (const tile of promptTiles.value) {
    for (const [modelId, response] of Object.entries(tile.responses)) {
      nodes.push({
        tileId: tile.id,
        modelId,
        response,
        prompt: tile.prompt,
        runtime: tileRuntimeProvider(tile),
        contextReceipt: tile.context_receipt,
        synthesisSources: tile.synthesis_sources || [],
        promptType: tile.prompt_type || 'standard',
        decisionEpisodeId: tile.decision_episode_id || null,
        webSearch: Boolean(tile.web_search)
      })
    }
  }
  return nodes
})

const workingNoteWorkspace = ref(null)
const workingNoteMetadata = ref(null)
const branchUnsavedDialog = ref(null)
const availableReaderWidth = ref(window.innerWidth)
const toolbar = ref(null)
const toolbarHeight = ref(52)
const { readerState, activeResponse, readerResponses, branchDraft, readerDirty, openReader, clearBranchDraft, persistReader, getBranchDrafts, clearSessionDrafts } = useCanvasReader({
  session, nodes: llmNodes, selectedNodes, store: canvasStore, emit, availableWidth: availableReaderWidth
})
let readerResizeObserver = null
// Get selected LLM nodes for debate functionality
const selectedLLMNodes = computed(() => {
  return selectedNodes.value
    .filter(id => id.startsWith('llm:'))
    .map(id => {
      const parts = id.split(':')
      return { tileId: parts[1], modelId: parts.slice(2).join(':') }
    })
})

const selectedCompletedLLMNodes = computed(() => {
  return selectedLLMNodes.value.filter(({ tileId, modelId }) => {
    const node = getResponseNode(tileId, modelId)
    return node?.response?.status === 'completed'
  })
})

const selectedSingleCompleted = computed(() => selectedCompletedLLMNodes.value.length === 1)

function getResponseNode(tileId, modelId) {
  return llmNodes.value.find(node => node.tileId === tileId && node.modelId === modelId) || null
}

function formatCount(count, singular, full = false) {
  if (!full) return `${count} ${singular[0].toUpperCase()}`
  return `${count} ${singular}${count === 1 ? '' : 's'}`
}

// Edge paths — cached via position snapshot to avoid recomputation during streaming.
// Content changes (chunks) don't affect edges; only position/structure changes do.
const promptToLLMEdges = shallowRef([])
const branchEdges = shallowRef([])
const debateEdgePaths = shallowRef([])
// Build a string from positions + structure only (no content).
// Cheap O(n) string concat that serves as a cache key for edge recomputation.
function buildEdgeSnapshot() {
  const parts = []
  for (const tile of promptTiles.value) {
    const p = tile.position
    parts.push(`p:${tile.id}:${p.x}:${p.y}:${p.width}:${p.height}:${tile.parent_tile_id || ''}:${tile.parent_model_id || ''}`)
    for (const [modelId, response] of Object.entries(tile.responses)) {
      const rp = response.position
      parts.push(`l:${tile.id}:${modelId}:${rp.x}:${rp.y}:${rp.width}:${rp.height}`)
    }
  }
  for (const debate of debates.value) {
    const dp = debate.position
    const stids = (debate.source_tile_ids || []).join(',')
    const pmodels = (debate.participating_models || []).join(',')
    parts.push(`d:${debate.id}:${dp.x}:${dp.y}:${dp.width}:${dp.height}:${stids}:${pmodels}`)
  }
  return parts.join('|')
}

function recomputeEdges() {
  // Prompt → LLM edges
  const p2l = []
  for (const tile of promptTiles.value) {
    const promptPos = cardBounds(tile.position, 'prompt')
    for (const [modelId, response] of Object.entries(tile.responses)) {
      const llmPos = cardBounds(response.position)
      const sourceX = promptPos.x + (promptPos.width || 200)
      const sourceY = promptPos.y + (promptPos.height || 120) / 2
      const targetX = llmPos.x
      const targetY = llmPos.y + (llmPos.height || 200) / 2
      const midX = (sourceX + targetX) / 2
      const path = `M ${sourceX} ${sourceY} C ${midX} ${sourceY}, ${midX} ${targetY}, ${targetX} ${targetY}`
      p2l.push({
        source: `prompt:${tile.id}`,
        target: `llm:${tile.id}:${modelId}`,
        color: response.color || '#7c5cff',
        path
      })
    }
  }
  promptToLLMEdges.value = p2l

  // Branch edges (LLM → child Prompt)
  const br = []
  for (const tile of promptTiles.value) {
    if (!tile.parent_tile_id || !tile.parent_model_id) continue
    const parentTile = promptTiles.value.find(t => t.id === tile.parent_tile_id)
    if (!parentTile || !parentTile.responses[tile.parent_model_id]) continue
    const parentPos = cardBounds(parentTile.responses[tile.parent_model_id].position)
    const childPos = cardBounds(tile.position, 'prompt')
    const sourceX = parentPos.x + (parentPos.width || 280)
    const sourceY = parentPos.y + (parentPos.height || 200) / 2
    const targetX = childPos.x
    const targetY = childPos.y + (childPos.height || 120) / 2
    const midX = (sourceX + targetX) / 2
    const path = `M ${sourceX} ${sourceY} C ${midX} ${sourceY}, ${midX} ${targetY}, ${targetX} ${targetY}`
    br.push({
      source: `llm:${tile.parent_tile_id}:${tile.parent_model_id}`,
      target: `prompt:${tile.id}`,
      path
    })
  }
  branchEdges.value = br

  // Debate edges (LLM → Debate)
  const de = []
  for (const debate of debates.value) {
    const debatePos = cardBounds(debate.position, 'debate')
    for (const sourceTileId of debate.source_tile_ids || []) {
      const sourceTile = promptTiles.value.find(t => t.id === sourceTileId)
      if (!sourceTile) continue
      for (const modelId of debate.participating_models || []) {
        if (!sourceTile.responses[modelId]) continue
        const llmPos = cardBounds(sourceTile.responses[modelId].position)
        const sourceX = llmPos.x + (llmPos.width || 280)
        const sourceY = llmPos.y + (llmPos.height || 200) / 2
        const targetX = debatePos.x
        const targetY = debatePos.y + (debatePos.height || 150) / 2
        const midX = (sourceX + targetX) / 2
        const path = `M ${sourceX} ${sourceY} C ${midX} ${sourceY}, ${midX} ${targetY}, ${targetX} ${targetY}`
        de.push({
          source: `llm:${sourceTileId}:${modelId}`,
          target: `debate:${debate.id}`,
          path
        })
      }
    }
  }
  debateEdgePaths.value = de
}

// Recompute edges only when positions or structure change, not on content updates
const edgeSnapshot = computed(() => buildEdgeSnapshot())
watch(edgeSnapshot, () => {
  recomputeEdges()
}, { immediate: true })

const transformStyle = computed(() => ({
  transform: `translate(${viewport.value.x}px, ${viewport.value.y}px) scale(${viewport.value.zoom})`
}))

// Minimap scale (canvas is max ~5000x5000, minimap is 150x100)
const MINIMAP_SCALE = 0.02

function getSurfaceSize() {
  if (!surface.value) {
    return {
      width: window.innerWidth,
      height: window.innerHeight
    }
  }

  return {
    width: surface.value.clientWidth || window.innerWidth,
    height: surface.value.clientHeight || window.innerHeight
  }
}

function minimapPromptStyle(tile) {
  return {
    left: `${tile.position.x * MINIMAP_SCALE}px`,
    top: `${tile.position.y * MINIMAP_SCALE}px`,
    width: `${Math.max(4, (tile.position.width || 200) * MINIMAP_SCALE)}px`,
    height: `${Math.max(3, (tile.position.height || 120) * MINIMAP_SCALE)}px`,
    background: 'var(--accent-primary)'
  }
}

function minimapLLMStyle(node) {
  return {
    left: `${node.response.position.x * MINIMAP_SCALE}px`,
    top: `${node.response.position.y * MINIMAP_SCALE}px`,
    width: `${Math.max(4, (node.response.position.width || 280) * MINIMAP_SCALE)}px`,
    height: `${Math.max(3, (node.response.position.height || 200) * MINIMAP_SCALE)}px`,
    background: node.response.color || '#7c5cff'
  }
}

const minimapViewportStyle = computed(() => {
  if (!surface.value) return {}
  const { width, height } = getSurfaceSize()
  const w = (width / viewport.value.zoom) * MINIMAP_SCALE
  const h = (height / viewport.value.zoom) * MINIMAP_SCALE
  const x = (-viewport.value.x / viewport.value.zoom) * MINIMAP_SCALE
  const y = (-viewport.value.y / viewport.value.zoom) * MINIMAP_SCALE
  return {
    left: `${x}px`,
    top: `${y}px`,
    width: `${w}px`,
    height: `${h}px`
  }
})

function panToNode(position) {
  const { width, height } = getSurfaceSize()
  const centerX = position.x + (position.width || 200) / 2
  const centerY = position.y + (position.height || 200) / 2
  const newX = -centerX * viewport.value.zoom + width / 2
  const newY = -centerY * viewport.value.zoom + height / 2
  
  viewport.value = { ...viewport.value, x: newX, y: newY }
  
  if (zoom && surface.value) {
    const transform = zoomIdentity
      .translate(newX, newY)
      .scale(viewport.value.zoom)
    select(surface.value)
      .transition()
      .duration(300)
      .call(zoom.transform, transform)
  }
}

// Watch for session changes
watch(() => props.sessionId, async (newId, oldId) => {
  // Persist the OLD session's viewport before switching away. CanvasContainer is reused
  // (v-else, not keyed) across /canvas/A -> /canvas/B, so onBeforeUnmount never fires on
  // a session switch — only on a true unmount (e.g. leaving Canvas entirely). Without
  // this, zoom/pan state for the session being left is silently lost. `oldId` guards
  // against firing on the initial (immediate: true) mount, when there's nothing to save.
  if (oldId && session.value?.id === oldId) {
    canvasStore.updateViewport(viewport.value)
    persistReader()
    await canvasStore.flushPendingState?.()
  }

  if (newId) {
    await canvasStore.loadSession(newId)
    if (props.sessionId !== newId || session.value?.id !== newId) return
    // Restore viewport from session
    if (session.value?.viewport) {
      const saved = session.value.viewport
      viewport.value = { x: Number.isFinite(saved.x) ? saved.x : 0, y: Number.isFinite(saved.y) ? saved.y : 0, zoom: Math.max(0.005, Math.min(3, Number(saved.zoom) || 1)) }
      if (zoom && surface.value) {
        const transform = zoomIdentity
          .translate(viewport.value.x, viewport.value.y)
          .scale(viewport.value.zoom)
        select(surface.value).call(zoom.transform, transform)
      }
    }
    emit('session-loaded', session.value)
  }
}, { immediate: true })

// Lifecycle
onMounted(async () => {
  window.addEventListener('focus', refreshFocusedPreferences)
  initZoom()
  if (typeof ResizeObserver !== 'undefined' && container.value) {
    readerResizeObserver = new ResizeObserver(entries => {
      for (const entry of entries) {
        if (entry.target === container.value) availableReaderWidth.value = entry.contentRect.width
        if (entry.target === toolbar.value) toolbarHeight.value = toolbar.value.offsetHeight
      }
    })
    readerResizeObserver.observe(container.value)
    if (toolbar.value) readerResizeObserver.observe(toolbar.value)
  }
  // Fire-and-forget: PromptDialog just renders whatever's in availableModels, so
  // don't block the rest of mount on this. Surface a failure via toast — silently
  // leaving availableModels empty makes PromptDialog look broken with no explanation.
  canvasStore.loadModels().then(() => {
    if (canvasStore.error) {
      toast.error(`Failed to load models: ${canvasStore.error}`)
    }
  })
  await loadCanvasPreferences()

  // Add click outside listener for dropdown
  document.addEventListener('click', handleClickOutside)

  // Check if OpenRouter API key is configured (desktop only)
  if (isDesktopApp()) {
    try {
      await refreshOpenRouterStatus()
    } catch (e) {
      console.error('Failed to check OpenRouter status:', e)
      hasApiKey.value = false
    }
    try {
      await refreshTwinIdentity()
    } catch (e) {
      console.error('Failed to load Twin Identity:', e)
    }
  }
})

onBeforeUnmount(() => {
  preferencesVersion++; apiStatusVersion++
  window.removeEventListener('focus', refreshFocusedPreferences)
  readerResizeObserver?.disconnect()
  // Save viewport state before unmounting
  if (session.value) {
    canvasStore.updateViewport(viewport.value)
  }
  
  // Remove click outside listener
  document.removeEventListener('click', handleClickOutside)
})

// Methods
function initZoom() {
  zoom = d3Zoom()
    .scaleExtent([0.005, 3])
    .filter((event) => {
      // Allow all non-wheel events
      if (event.type !== 'wheel') return true
      // Block wheel events from inside nodes (let them scroll)
      if (event.target.closest('.prompt-node') ||
          event.target.closest('.llm-node') ||
          event.target.closest('.debate-node') ||
          event.target.closest('.prompt-tile') ||
          event.target.closest('.debate-tile')) {
        return false
      }
      return true
    })
    .on('zoom', (event) => {
      viewport.value = {
        x: event.transform.x,
        y: event.transform.y,
        zoom: event.transform.k
      }
    })

  if (surface.value) {
    select(surface.value).call(zoom)
  }
}

function setViewport(value) {
  viewport.value = value
  if (surface.value && zoom) select(surface.value).call(zoom.transform, zoomIdentity.translate(value.x, value.y).scale(value.zoom))
}
function fitAll() {
  const { width, height } = getSurfaceSize()
  setViewport(fitViewport(canvasBounds(promptTiles.value, debates.value), width, height))
}
function focusSelected() {
  const { width, height } = getSurfaceSize()
  setViewport(fitViewport(canvasBounds(promptTiles.value, debates.value).filter(node => selectedNodes.value.includes(node.id)), width, height))
}
defineExpose({ openReader, readerState, branchDraft, readerDirty, clearBranchDraft, persistReader, fitAll, focusSelected, guardLeave, workingNoteWorkspace, refreshSettings })
function resetZoom() {
  if (surface.value && zoom) {
    const { width, height } = getSurfaceSize()
    const worldX = (width / 2 - viewport.value.x) / viewport.value.zoom
    const worldY = (height / 2 - viewport.value.y) / viewport.value.zoom
    select(surface.value).transition().duration(500)
      .call(zoom.transform, zoomIdentity.translate(width / 2 - worldX, height / 2 - worldY))
  }
}

function zoomIn() {
  if (surface.value && zoom) {
    select(surface.value)
      .transition()
      .duration(300)
      .call(zoom.scaleBy, 1.3)
  }
}

function zoomOut() {
  if (surface.value && zoom) {
    select(surface.value)
      .transition()
      .duration(300)
      .call(zoom.scaleBy, 0.7)
  }
}

// Node drag handlers
function handlePromptDrag(tileId, position) {
  canvasStore.updateTilePosition(tileId, position)
}

function handleLLMDrag(tileId, modelId, position) {
  canvasStore.updateLLMNodePosition(tileId, modelId, position)
}

function handleDebateDrag(debateId, position) {
  canvasStore.updateTilePosition(debateId, position)
}

// Node delete handlers
async function handleDeletePrompt(tileId) {
  if (!confirm('Delete this prompt and all its responses? This action cannot be undone.')) {
    return
  }
  
  try {
    await canvasStore.deleteTile(tileId)
    // Remove related nodes from selection
    selectedNodes.value = selectedNodes.value.filter(id => !id.includes(tileId))
  } catch (err) {
    console.error('Failed to delete prompt:', err)
  }
}

async function handleDeleteLLMNode(info) {
  if (!confirm('Delete this model response? This action cannot be undone.')) {
    return
  }

  const nodeId = `llm:${info.tileId}:${info.modelId}`
  try {
    await canvasStore.deleteResponse(info.tileId, info.modelId)
    selectedNodes.value = selectedNodes.value.filter(id => id !== nodeId)
  } catch (err) {
    console.error('Failed to delete LLM response:', err)
  }
}

// Handle regenerate response
async function handleRegenerate({ tileId, modelId }) {
  try {
    await canvasStore.regenerateResponse(tileId, modelId)
  } catch (err) {
    console.error('Failed to regenerate response:', err)
  }
}

function tileRuntimeProvider(tile) {
  if (tile?.runtime_provider) return tile.runtime_provider
  const usesVaultContext = tile?.prompt_type === 'decision' ||
    ['knowledge_search', 'semantic', 'twin', 'full_history', 'compact'].includes(tile?.context_mode)
  return usesVaultContext && (tile?.twin_llm_provider || twinLlmProvider.value) === 'ollama'
    ? 'ollama' : 'openrouter'
}

// Handle showing the add model dialog
async function handleShowAddModelDialog({ tileId }) {
  // Find the tile and get all existing model IDs
  const tile = promptTiles.value.find(t => t.id === tileId)
  if (!tile) return

  const existingModelIds = Object.keys(tile.responses || {})
  const runtimeProvider = tileRuntimeProvider(tile)
  addModelContext.value = {
    tileId,
    existingModelIds,
    models: runtimeProvider === 'ollama' ? [] : availableModels.value,
    isLocal: runtimeProvider === 'ollama',
    runtimeProvider
  }
  showAddModelDialog.value = true
}

// Handle follow-up from LLM node (quick continuation with same model)
function handleFollowUp({ tileId, modelId, prompt }) {
  handleLLMBranch(tileId, modelId, prompt, 'full_history', [modelId])
}

async function handleThinkHarder({ tileId, modelId, webSearch }) {
  try {
    await canvasStore.thinkHarderFromResponse(tileId, modelId, { webSearch })
  } catch (err) {
    console.error('Failed to run think harder:', err)
    saveMessage.value = {
      type: 'error',
      text: err.message || 'Failed to run think harder'
    }
    setTimeout(() => { saveMessage.value = null }, 5000)
  }
}

async function handleDecisionFeedback({ tileId, modelId, action }) {
  const responseNode = getResponseNode(tileId, modelId)
  const label = responseNode?.response?.model_name || modelId

  try {
    if (action === 'useful') {
      await canvasStore.recordPreferenceFeedback(
        tileId,
        modelId,
        'accept',
        'Decision Mirror reflection marked useful'
      )
      showCanvasMessage('success', `Marked ${label} useful`, 2000)
    } else if (action === 'not_me') {
      await canvasStore.recordPreferenceFeedback(
        tileId,
        modelId,
        'reject',
        'Decision Mirror reflection marked Not Me'
      )
      showCanvasMessage('success', `Recorded Not Me for ${label}`, 2000)
    } else if (action === 'save_insight') {
      const content = responseNode?.response?.content?.trim()
      await canvasStore.captureInsight('reasoning_pattern', content || 'Decision Mirror reflection saved as insight', {
        rationale: 'Saved from Decision Mirror one-click feedback',
        response: {
          tile_id: tileId,
          model_id: modelId
        },
        confidence: 0.75
      })
      showCanvasMessage('success', 'Saved reflection insight', 2000)
    } else if (action === 'reject_pattern') {
      await canvasStore.recordPreferenceFeedback(
        tileId,
        modelId,
        'reject',
        'Decision Mirror pattern rejected'
      )
      showCanvasMessage('success', `Rejected pattern from ${label}`, 2000)
    }
  } catch (err) {
    console.error('Failed to record decision feedback:', err)
    showCanvasMessage('error', err.message || 'Failed to record decision feedback')
  }
}

// Handle add model dialog submit
async function handleAddModelDialogSubmit(newModelIds) {
  if (!addModelContext.value || newModelIds.length === 0) return

  try {
    await canvasStore.addModelToTile(addModelContext.value.tileId, newModelIds)
  } catch (err) {
    console.error('Failed to add models to tile:', err)
  } finally {
    showAddModelDialog.value = false
    addModelContext.value = null
  }
}

// Handle add model dialog cancel
function handleAddModelDialogCancel() {
  showAddModelDialog.value = false
  addModelContext.value = null
}

async function handleDeleteDebate(debateId) {
  if (!confirm('Delete this debate? This action cannot be undone.')) {
    return
  }
  
  try {
    await canvasStore.deleteTile(debateId)
    selectedNodes.value = selectedNodes.value.filter(id => id !== `debate:${debateId}`)
    expandedDebates.value = expandedDebates.value.filter(id => id !== debateId)
  } catch (err) {
    console.error('Failed to delete debate:', err)
  }
}

// Node selection handler
function handleNodeSelect({ tileId, modelId }) {
  const nodeId = `llm:${tileId}:${modelId}`
  const index = selectedNodes.value.indexOf(nodeId)
  if (index === -1) {
    selectedNodes.value.push(nodeId)
  } else {
    selectedNodes.value.splice(index, 1)
  }
}

function clearSelection() {
  selectedNodes.value = []
}

async function handleRecordFeedback(feedbackType) {
  if (!selectedSingleCompleted.value) return

  const [selectedNode] = selectedCompletedLLMNodes.value
  const responseNode = getResponseNode(selectedNode.tileId, selectedNode.modelId)
  const label = responseNode?.response?.model_name || selectedNode.modelId
  const promptText = feedbackType === 'accept'
    ? `Optional note for why ${label} matches you. Leave blank to just record the signal.`
    : `Optional note for why ${label} does not match you. Leave blank to just record the signal.`
  const rationale = globalThis.prompt?.(promptText, '')
  if (typeof rationale !== 'string') return

  try {
    await canvasStore.recordPreferenceFeedback(
      selectedNode.tileId,
      selectedNode.modelId,
      feedbackType,
      rationale.trim() || null
    )
    clearSelection()
    showCanvasMessage(
      'success',
      feedbackType === 'accept'
        ? `Recorded that ${label} matches you`
        : `Recorded that ${label} does not match you`,
      2500
    )
  } catch (err) {
    console.error('Failed to record canvas feedback:', err)
    showCanvasMessage('error', err.message || 'Failed to record feedback')
  }
}

async function handleRankSelection() {
  if (selectedCompletedLLMNodes.value.length < 2) return

  const rankedResponses = selectedCompletedLLMNodes.value.map(({ tileId, modelId }, index) => {
    const responseNode = getResponseNode(tileId, modelId)
    const label = responseNode?.response?.model_name || modelId
    return {
      rank: index + 1,
      tileId,
      modelId,
      label
    }
  })

  const preview = rankedResponses
    .map(item => `${item.rank}. ${item.label}`)
    .join('\n')
  const rationale = globalThis.prompt?.(
    `Current selection order will be stored as the ranking:\n\n${preview}\n\nOptional note about why this ordering fits you:`,
    ''
  )
  if (typeof rationale !== 'string') return

  try {
    await canvasStore.recordSelectionRanking(
      rankedResponses.map(item => ({
        tile_id: item.tileId,
        model_id: item.modelId
      })),
      rationale.trim() || null
    )
    clearSelection()
    showCanvasMessage('success', 'Recorded preference ranking', 2500)
  } catch (err) {
    console.error('Failed to record ranking:', err)
    showCanvasMessage('error', err.message || 'Failed to record ranking')
  }
}

async function handleCorrectResponse() {
  if (!selectedSingleCompleted.value) return

  const [selectedNode] = selectedCompletedLLMNodes.value
  const responseNode = getResponseNode(selectedNode.tileId, selectedNode.modelId)
  const label = responseNode?.response?.model_name || selectedNode.modelId
  const content = globalThis.prompt?.(
    `What correction should Grafyn remember about ${label}'s response?`,
    ''
  )
  if (typeof content !== 'string') return
  if (!content.trim()) {
    showCanvasMessage('error', 'Correction cannot be empty')
    return
  }

  const rationale = globalThis.prompt?.(
    'Optional note about what was wrong or what evidence supports the correction.',
    ''
  )
  if (typeof rationale !== 'string') return

  try {
    await canvasStore.recordCorrectionFeedback(
      selectedNode.tileId,
      selectedNode.modelId,
      content.trim(),
      rationale.trim() || null
    )
    clearSelection()
    showCanvasMessage('success', 'Recorded correction', 2500)
  } catch (err) {
    console.error('Failed to record correction:', err)
    showCanvasMessage('error', err.message || 'Failed to record correction')
  }
}

async function handleCaptureInsight() {
  if (!session.value) return

  const kind = globalThis.prompt?.(
    'Record kind? Use fact, preference, or reasoning_pattern.',
    'fact'
  )
  if (typeof kind !== 'string') return

  const normalizedKind = kind.trim().toLowerCase()
  if (!['fact', 'preference', 'reasoning_pattern'].includes(normalizedKind)) {
    showCanvasMessage('error', 'Insight kind must be fact, preference, or reasoning_pattern')
    return
  }

  const content = globalThis.prompt?.(
    'What should be captured as a durable user-model record?',
    ''
  )
  if (typeof content !== 'string') return
  if (!content.trim()) {
    showCanvasMessage('error', 'Insight content cannot be empty')
    return
  }

  const rationale = globalThis.prompt?.(
    'Optional note about why this matters or what evidence supports it.',
    ''
  )
  if (typeof rationale !== 'string') return

  const evidenceNode = selectedLLMNodes.value.length === 1
    ? {
        tile_id: selectedLLMNodes.value[0].tileId,
        model_id: selectedLLMNodes.value[0].modelId
      }
    : null

  try {
    await canvasStore.captureInsight(normalizedKind, content.trim(), {
      rationale: rationale.trim() || null,
      response: evidenceNode
    })
    showCanvasMessage('success', 'Captured twin insight', 2500)
  } catch (err) {
    console.error('Failed to capture insight:', err)
    showCanvasMessage('error', err.message || 'Failed to capture insight')
  }
}

async function handleExportTwinData() {
  if (!session.value || exportingTwin.value) return

  exportingTwin.value = true
  try {
    const bundle = await canvasStore.exportTwinData()
    showCanvasMessage(
      'success',
      `Twin export ready: ${bundle.approved_user_records.count} approved / ${bundle.candidate_user_records.count} candidate / ${bundle.rejected_user_records.count} rejected`,
      5000
    )
  } catch (err) {
    console.error('Failed to export twin data:', err)
    showCanvasMessage('error', err.message || 'Failed to export twin data')
  } finally {
    exportingTwin.value = false
  }
}

async function refreshOpenRouterStatus() {
  const version = ++apiStatusVersion
  const status = await settingsApi.getOpenRouterStatus()
  if (version === apiStatusVersion) hasApiKey.value = status?.is_configured || false
  return status?.is_configured || false
}

async function refreshTwinIdentity() {
  const setup = await twinApi.getConstitutionSetup()
  twinIdentity.value = {
    name: setup?.twin_name || '',
    role: setup?.twin_role || ''
  }
}

async function saveInlineTwinIdentity(identitySetup) {
  const existing = await twinApi.getConstitutionSetup()
  const nextSetup = {
    ...existing,
    twin_name: identitySetup.twin_name,
    twin_role: identitySetup.twin_role,
    source_boundaries: existing?.source_boundaries || [],
    values: existing?.values || [],
    tastes: existing?.tastes || [],
    constraints: existing?.constraints || [],
    somatic_cues: existing?.somatic_cues || [],
    action_tendencies: existing?.action_tendencies || []
  }
  await twinApi.saveConstitutionSetup(nextSetup)
  twinIdentity.value = {
    name: nextSetup.twin_name || '',
    role: nextSetup.twin_role || ''
  }
}

async function refreshFocusedPreferences() {
  await Promise.allSettled([loadCanvasPreferences(), refreshOpenRouterStatus()])
}
async function loadCanvasPreferences() {
  const version = ++preferencesVersion
  try {
    const settingsData = await settingsApi.get()
    if (version !== preferencesVersion) return
    smartWebSearch.value = settingsData?.smart_web_search ?? true
    twinLlmProvider.value = settingsData?.twin_llm_provider || 'openrouter'
    ollamaModel.value = settingsData?.ollama_model || ''
    configuredApiModel.value = settingsData?.llm_model || ''
    ollamaEndpoint.value = settingsData?.ollama_base_url || 'http://localhost:11434'
    runtimeChoice.value = rememberedRuntime(settingsData)
    canvasModelPresets.value = Array.isArray(settingsData?.canvas_model_presets)
      ? settingsData.canvas_model_presets
      : []
  } catch (err) {
    if (version !== preferencesVersion) return
    console.error('Failed to load canvas preferences:', err)
    canvasModelPresets.value = []
  }
}

function showCanvasMessage(type, text, duration = 5000) {
  saveMessage.value = { type, text }
  setTimeout(() => {
    if (saveMessage.value?.text === text) {
      saveMessage.value = null
    }
  }, duration)
}

function createPresetId() {
  if (globalThis.crypto?.randomUUID) {
    return globalThis.crypto.randomUUID()
  }
  return `preset-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`
}

async function persistCanvasModelPresets(nextPresets, failureText) {
  const previousPresets = canvasModelPresets.value.map(preset => ({
    ...preset,
    model_ids: [...preset.model_ids]
  }))

  canvasModelPresets.value = nextPresets

  try {
    await settingsApi.update({
      canvas_model_presets: nextPresets
    })
  } catch (err) {
    canvasModelPresets.value = previousPresets
    console.error('Failed to persist canvas model presets:', err)
    showCanvasMessage('error', failureText)
    throw err
  }
}

async function handleCreatePreset({ name, modelIds }) {
  const nextPresets = [
    ...canvasModelPresets.value,
    {
      id: createPresetId(),
      name,
      model_ids: [...new Set(modelIds)]
    }
  ]

  try {
    await persistCanvasModelPresets(nextPresets, 'Failed to save preset')
    showCanvasMessage('success', `Saved preset "${name}"`, 2500)
  } catch (_) { /* persistCanvasModelPresets handles error display */ }
}

async function handleUpdatePreset({ id, modelIds }) {
  const existing = canvasModelPresets.value.find(preset => preset.id === id)
  if (!existing) return

  const nextPresets = canvasModelPresets.value.map(preset => (
    preset.id === id
      ? { ...preset, model_ids: [...new Set(modelIds)] }
      : preset
  ))

  try {
    await persistCanvasModelPresets(nextPresets, 'Failed to update preset')
    toast.success(`Updated preset "${existing.name}"`, 2500)
    showCanvasMessage('success', `Updated preset "${existing.name}"`, 2500)
  } catch (_) { /* persistCanvasModelPresets handles error display */ }
}

async function handleDeletePreset(id) {
  const existing = canvasModelPresets.value.find(preset => preset.id === id)
  if (!existing) return

  const nextPresets = canvasModelPresets.value.filter(preset => preset.id !== id)

  try {
    await persistCanvasModelPresets(nextPresets, 'Failed to delete preset')
    showCanvasMessage('success', `Deleted preset "${existing.name}"`, 2500)
  } catch (_) { /* persistCanvasModelPresets handles error display */ }
}

// Debate expand/collapse
function expandDebate(debateId) {
  if (!expandedDebates.value.includes(debateId)) {
    expandedDebates.value.push(debateId)
  }
}

function collapseDebate(debateId) {
  expandedDebates.value = expandedDebates.value.filter(id => id !== debateId)
}

// Handle "+ New Prompt" click - check API key first
async function handleNewPromptClick() {
  branchContext.value = null
  synthesisSources.value = []
  initialPrompt.value = !session.value?.prompt_tiles?.length ? session.value?.description || '' : ''
  runtimeChoice.value = rememberedRuntime({ ollama_model: ollamaModel.value, llm_model: configuredApiModel.value })
  if (isDesktopApp()) {
    try {
      await refreshOpenRouterStatus()
    } catch (err) {
      console.error('Failed to refresh OpenRouter status:', err)
    }
    try {
      await refreshTwinIdentity()
    } catch (err) {
      console.error('Failed to refresh Twin Identity:', err)
    }
  }
  showPromptDialog.value = true
}

async function handlePromptSubmit({
  prompt,
  promptType = 'standard',
  decisionMetadata = null,
  models,
  systemPrompt,
  temperature,
  maxTokens = null,
  contextMode,
  twinAnswerMode = 'simulation',
  webSearch,
  reasoningEffort = 'none',
  twinLlmProvider: selectedTwinLlmProvider = null,
  twinIdentitySetup = null,
  runtimeProvider = null,
  preparedContextId = null,
  synthesisSources: selectedSources = []
}) {
  const usesLocalTwinRuntime = runtimeProvider === 'ollama' ||
    (!runtimeProvider && selectedTwinLlmProvider === 'ollama')
  const runtimeOptions = { runtimeProvider, preparedContextId, synthesisSources: selectedSources }

  if (isDesktopApp() && !usesLocalTwinRuntime) {
    try {
      if (!(await refreshOpenRouterStatus())) {
        showApiKeyRequired.value = true
        return
      }
    } catch (err) {
      console.error('Failed to refresh OpenRouter status before submit:', err)
      showApiKeyRequired.value = true
      return
    }
  }

  if (twinIdentitySetup) {
    try {
      await saveInlineTwinIdentity(twinIdentitySetup)
    } catch (err) {
      console.error('Failed to save Twin Identity before submit:', err)
      saveMessage.value = {
        type: 'error',
        text: err.message || 'Failed to save Twin Identity'
      }
      setTimeout(() => { saveMessage.value = null }, 5000)
      return
    }
  }

  submittingPrompt.value = true
  const activeBranchContext = branchContext.value

  try {
    if (activeBranchContext?.parentDebateId) {
      await canvasStore.sendPrompt(
        prompt,
        models,
        systemPrompt,
        temperature,
        maxTokens,
        null,
        null,
        contextMode || 'none',
        twinAnswerMode || 'simulation',
        webSearch || false,
        undefined,
        promptType,
        decisionMetadata,
        reasoningEffort,
        selectedTwinLlmProvider,
        activeBranchContext.parentDebateId,
        runtimeOptions
      )
    } else if (activeBranchContext) {
      // Branching from a tile
      await canvasStore.branchFromResponse(
        activeBranchContext.parentTileId,
        activeBranchContext.parentModelId,
        prompt,
        models,
        systemPrompt,
        temperature,
        maxTokens,
        contextMode || 'none',
        twinAnswerMode || 'simulation',
        webSearch || false,
        undefined,
        promptType,
        decisionMetadata,
        reasoningEffort,
        selectedTwinLlmProvider,
        runtimeOptions
      )
    } else {
      // Regular prompt
      await canvasStore.sendPrompt(
        prompt,
        models,
        systemPrompt,
        temperature,
        maxTokens,
        null,
        null,
        contextMode || 'none',
        twinAnswerMode || 'simulation',
        webSearch || false,
        undefined,
        promptType,
        decisionMetadata,
        reasoningEffort,
        selectedTwinLlmProvider,
        null,
        runtimeOptions
      )
    }
    showPromptDialog.value = false
    if (activeBranchContext) branchContext.value = null
    clearBranchDraft()
  } catch (err) {
    console.error('Failed to send prompt:', err)
    saveMessage.value = {
      type: 'error',
      text: err.message || 'Failed to send prompt'
    }
    setTimeout(() => { saveMessage.value = null }, 5000)
  } finally {
    submittingPrompt.value = false

  }
}

const contextRevision = computed(() => JSON.stringify([session.value?.pinned_note_ids, session.value?.working_memory, session.value?.prompt_tiles, ollamaEndpoint.value, settingsRevision.value]))
function submitReaderBranch(input) {
  branchContext.value = { parentTileId: input.parentTileId, parentModelId: input.parentModelId }
  return handlePromptSubmit(input)
}
function reviewInsertion(node) {
  const tile = session.value?.prompt_tiles.find(item => item.id === node.tileId)
  insertionDraft.value = { content: node.response.content, sources: tile?.synthesis_sources || [] }
}
async function insertReviewedDraft(text) {
  openReader(null, null, 'note')
  if (await workingNoteWorkspace.value?.insertText(text)) insertionDraft.value = null
}
function inspectSynthesisSource(source) {
  openReader(source.tile_id, source.model_id, 'read')
  insertionDraft.value = null
}
function startSynthesis(nodes) {
  synthesisSources.value = nodes.map(node => ({ tile_id: node.tileId, model_id: node.modelId, response_id: node.response.id }))
  branchContext.value = null
  initialPrompt.value = 'Draft a synthesis of the selected responses: supplied evidence, agreements and disagreements, assumptions, working conclusion, unresolved questions, and next actions. Keep source references and preserve uncertainty.'
  const first = nodes[0]
  runtimeChoice.value = { provider: first?.runtime || 'openrouter', models: first ? [first.modelId] : [] }
  showPromptDialog.value = true
}

// Handle branch from LLM node
function handleLLMBranch(tileId, modelId, prompt, contextMode = 'none', selectedModels = null) {
  // Get parent context
  const parentInfo = canvasStore.getParentResponseContent(tileId, modelId)
  branchContext.value = {
    parentTileId: tileId,
    parentModelId: modelId,
    parentContent: parentInfo
  }
  
  // If prompt is provided directly (inline branch), submit immediately
  if (prompt) {
    // Use selected models if provided, otherwise fall back to parent model
    const models = selectedModels && selectedModels.length > 0 ? selectedModels : [modelId]
    const parentTile = canvasStore.currentSession?.prompt_tiles?.find(tile => tile.id === tileId)
    handlePromptSubmit({
      prompt,
      models,
      systemPrompt: null,
      temperature: 0.7,
      maxTokens: null,
      contextMode,
      webSearch: false,
      reasoningEffort: parentTile?.reasoning_effort || 'none',
      runtimeProvider: tileRuntimeProvider(parentTile)
    })
  } else {
    openReader(tileId, modelId, 'branch')
  }
}

function closeBranchDialog() {
  showPromptDialog.value = false
  branchContext.value = null
}

async function handleStartDebate() {
  if (selectedLLMNodes.value.length < 2) return

  // Extract unique models and tile IDs from selected LLM nodes
  const models = new Set()
  const tileIds = new Set()
  
  for (const node of selectedLLMNodes.value) {
    models.add(node.modelId)
    tileIds.add(node.tileId)
  }

  try {
    const providers = new Set(Array.from(tileIds).map(id => tileRuntimeProvider(promptTiles.value.find(tile => tile.id === id))))
    if (providers.size !== 1) {
      throw new Error('These responses use different runtimes. Choose responses from one runtime before starting a debate.')
    }
    await canvasStore.startDebate(Array.from(tileIds), Array.from(models), 'auto', 2, [...providers][0])
    clearSelection()
  } catch (err) {
    console.error('Failed to start debate:', err)
    saveMessage.value = {
      type: 'error',
      text: err.message || 'Failed to start debate'
    }
    setTimeout(() => { saveMessage.value = null }, 5000)
  }
}

function handleDebateReply(debateId) {
  const debate = canvasStore.debates.find(item => item.id === debateId)
  branchContext.value = {
    parentDebateId: debateId,
    parentContent: debate?.recap || ''
  }
  showPromptDialog.value = true
}

async function handleDebateContinue(debateId, prompt) {
  try {
    await canvasStore.continueDebate(debateId, prompt)
  } catch (err) {
    console.error('Failed to continue debate:', err)
    showCanvasMessage('error', err.message || 'Failed to continue debate')
  }
}

function handleSaveAsNote() {
  openReader(null, null, 'note')
}
async function refreshSettings() {
  settingsRevision.value++
  await loadCanvasPreferences()
  await refreshOpenRouterStatus()
  await workingNoteWorkspace.value?.reload()
}
async function guardLeave() {
  if (workingNoteWorkspace.value && !await workingNoteWorkspace.value.guardLeave()) return false
  if (readerDirty.value) {
    const choice = await branchUnsavedDialog.value.ask()
    if (choice === 'stay') return false
    if (choice === 'save') {
      const text = getBranchDrafts().map(draft => `### Unsent branch draft (${draft.response})\n\n${draft.prompt}`).join('\n\n')
      if (!workingNoteWorkspace.value) return false
      if (!workingNoteWorkspace.value.containsText?.(text) && !await workingNoteWorkspace.value.insertText(text)) return false
      if (!await workingNoteWorkspace.value.save()) return false
    }
    clearSessionDrafts()
  }
  persistReader()
  if (session.value) canvasStore.updateViewport(viewport.value)
  await canvasStore.flushPendingState?.()
  return true
}
onBeforeRouteLeave(guardLeave)
onBeforeRouteUpdate(async (to, from) => to.params.id === from.params.id || await guardLeave())
// Close arrange menu when clicking outside
function handleClickOutside(event) {
  if (arrangeDropdown.value && !arrangeDropdown.value.contains(event.target)) {
    showArrangeMenu.value = false
  }
  if (twinActionsDropdown.value && !twinActionsDropdown.value.contains(event.target)) {
    showTwinActionsMenu.value = false
  }
}

function handleTwinMenuAction(action) {
  action()
  showTwinActionsMenu.value = false
}

// Explicit Arrange is the only operation that relocates existing cards.
async function handleAutoArrange() {
  if (!session.value || !promptTiles.value.length) return
  arranging.value = true
  try {
    await canvasStore.autoArrange(arrangeCanvas(promptTiles.value, debates.value))
  } catch (err) {
    toast.error(`Failed to arrange: ${err.message || err}`)
  } finally {
    arranging.value = false
  }
}
</script>

<style scoped>
.canvas-container {
  width: 100%;
  height: 100%;
  display: flex;
  flex-direction: column;
  background: var(--bg-primary);
  position: relative;
  overflow: hidden;
}

.canvas-toolbar {
  display: flex;
  flex-wrap: wrap;
  gap: var(--spacing-xs);
  align-items: center;
  justify-content: space-between;
  padding: var(--spacing-xs) var(--spacing-md);
  border-bottom: 1px solid var(--border-subtle);
  background: var(--bg-secondary);
  z-index: 20;
  flex-shrink: 0;
}

.toolbar-left {
  display: flex;
  min-width: 0;
  max-width: 100%;
  align-items: center;
  gap: var(--spacing-md);
}

.session-title {
  font-weight: 600;
  color: var(--text-primary);
  min-width: 0;
  max-width: 280px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.toolbar-stats {
  font-size: 0.75rem;
  color: var(--text-muted);
  display: flex;
  gap: var(--spacing-xs);
  white-space: nowrap;
}

.stat-divider {
  color: var(--bg-tertiary);
}

.linked-note-badge {
  font-size: 0.6875rem;
  padding: 2px 6px;
  background: rgba(74, 222, 128, 0.2);
  color: var(--accent-green, #4ade80);
  border-radius: var(--radius-sm);
}

.toolbar-divider {
  width: 1px;
  height: 20px;
  background: var(--bg-tertiary);
  margin: 0 var(--spacing-xs);
}

.toolbar-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--spacing-xs);
  min-width: 0;
}

/* Arrange Dropdown */
.arrange-dropdown,
.toolbar-dropdown {
  position: relative;
  display: inline-block;
}


.dropdown-menu {
  position: absolute;
  top: calc(100% + 8px);
  right: 0;
  min-width: 280px;
  background: var(--bg-secondary);
  border: 1px solid var(--border-default);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-lg);
  backdrop-filter: blur(12px);
  z-index: 100;
  overflow: hidden;
}

.dropdown-header {
  padding: var(--spacing-sm) var(--spacing-md);
  font-size: 0.75rem;
  font-weight: 600;
  color: var(--text-muted);
  text-transform: uppercase;
  letter-spacing: 0.5px;
  border-bottom: 1px solid var(--border-subtle);
}

.dropdown-item {
  width: 100%;
  display: flex;
  align-items: center;
  gap: var(--spacing-sm);
  padding: var(--spacing-sm) var(--spacing-md);
  background: transparent;
  border: none;
  cursor: pointer;
  transition: background 0.15s;
}

.dropdown-item:hover {
  background: var(--bg-tertiary);
  border-radius: var(--radius-sm);
}

.dropdown-item:disabled {
  cursor: not-allowed;
  opacity: 0.5;
}

.dropdown-item:disabled:hover {
  background: transparent;
}

.dropdown-item.active {
  background: color-mix(in srgb, var(--accent-primary) 15%, transparent);
  border-left: 3px solid var(--accent-primary);
}

.layout-icon {
  font-size: 1.25rem;
  flex-shrink: 0;
}

.layout-info {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 2px;
}

.layout-name {
  font-size: 0.875rem;
  font-weight: 500;
  color: var(--text-primary);
}

.layout-desc {
  font-size: 0.75rem;
  color: var(--text-muted);
}

.twin-actions-menu {
  min-width: 220px;
}

.close-btn {
  width: 30px;
  height: 30px;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}

.close-btn:hover {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.zoom-level {
  font-size: 0.75rem;
  color: var(--text-muted);
  min-width: 45px;
  text-align: center;
}

.canvas-surface {
  flex: 1;
  width: 100%;
  height: 100%;
  overflow: hidden;
  cursor: grab;
  background:
    radial-gradient(circle at center, var(--bg-secondary) 0%, var(--bg-primary) 100%),
    repeating-linear-gradient(
      0deg,
      transparent,
      transparent 49px,
      var(--bg-tertiary) 49px,
      var(--bg-tertiary) 50px
    ),
    repeating-linear-gradient(
      90deg,
      transparent,
      transparent 49px,
      var(--bg-tertiary) 49px,
      var(--bg-tertiary) 50px
    );
  background-size: 100% 100%, 50px 50px, 50px 50px;
}

.canvas-surface:active {
  cursor: grabbing;
}

.canvas-content {
  transform-origin: 0 0;
  position: relative;
  width: 100%;
  height: 100%;
}

.edges-layer {
  position: absolute;
  top: 0;
  left: 0;
  width: 10000px;
  height: 10000px;
  pointer-events: none;
  z-index: 0;
  overflow: visible;
}

/* Node edge styles */
.node-edge {
  fill: none;
  stroke-width: 2.5;
  stroke-linecap: round;
  transition: stroke 0.15s;
}

.node-edge.prompt-to-llm {
  /* Stroke color set dynamically via style attribute, fallback to theme color */
  stroke: var(--accent-primary);
  filter: drop-shadow(0 0 2px color-mix(in srgb, var(--accent-primary) 40%, transparent));
}

.node-edge.branch-edge {
  stroke: var(--accent-primary);
  stroke-width: 2;
  stroke-dasharray: 8 4;
  filter: drop-shadow(0 0 2px color-mix(in srgb, var(--accent-primary) 40%, transparent));
}

.node-edge.debate-edge {
  stroke: var(--accent-cyan);
  stroke-width: 2;
  filter: drop-shadow(0 0 3px color-mix(in srgb, var(--accent-cyan) 50%, transparent));
}

/* Legacy tile-edge for backwards compatibility */
.tile-edge {
  fill: none;
  stroke: var(--accent-primary);
  stroke-width: 3;
  stroke-linecap: round;
  filter: drop-shadow(0 0 3px color-mix(in srgb, var(--accent-primary) 50%, transparent));
}

.tile-edge.debate-edge {
  stroke: var(--accent-cyan);
  filter: drop-shadow(0 0 3px color-mix(in srgb, var(--accent-cyan) 50%, transparent));
}

/* Minimap */
.minimap {
  position: absolute;
  top: 60px;
  right: 16px;
  width: 150px;
  height: 100px;
  background: var(--bg-secondary);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  overflow: hidden;
  z-index: 50;
  box-shadow: 0 2px 8px rgba(0, 0, 0, 0.2);
}

.minimap-content {
  position: relative;
  width: 100%;
  height: 100%;
}

/* New node-based minimap styles */
.minimap-node {
  position: absolute;
  border-radius: 1px;
  opacity: 0.7;
  cursor: pointer;
  transition: opacity 0.15s;
}

.minimap-node:hover {
  opacity: 1;
}

.minimap-prompt {
  background: var(--accent-primary);
}



/* Legacy minimap-tile for backwards compatibility */
.minimap-tile {
  position: absolute;
  background: var(--accent-primary);
  border-radius: 1px;
  opacity: 0.7;
  cursor: pointer;
}

.minimap-tile:hover {
  opacity: 1;
}

.minimap-viewport {
  position: absolute;
  border: 1px solid var(--text-primary);
  background: rgba(255, 255, 255, 0.1);
  pointer-events: none;
}

.canvas-floating-actions {
  position: absolute;
  bottom: var(--spacing-lg);
  left: 50%;
  transform: translateX(-50%);
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: var(--spacing-sm);
  padding: var(--spacing-sm);
  background: var(--bg-secondary);
  border: 1px solid var(--border-default);
  border-radius: var(--radius-lg);
  box-shadow: 0 4px 12px rgba(0, 0, 0, 0.3);
  z-index: 10;
}

.loading-overlay,
.arranging-overlay {
  position: absolute;
  inset: 0;
  background: rgba(15, 15, 16, 0.8);
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  color: var(--text-muted);
  z-index: 100;
}

.arranging-overlay {
  z-index: 150;
}

.spinner {
  width: 32px;
  height: 32px;
  border: 3px solid var(--bg-tertiary);
  border-top-color: var(--accent-primary);
  border-radius: 50%;
  animation: spin 1s linear infinite;
  margin-bottom: var(--spacing-sm);
}

@keyframes spin {
  to { transform: rotate(360deg); }
}


.btn-ghost {
  background: transparent;
  color: var(--text-secondary);
}

.btn-ghost:hover {
  background: var(--bg-tertiary);
}

.icon {
  font-size: 1rem;
  line-height: 1;
}

.save-toast {
  position: absolute;
  top: 60px;
  right: var(--spacing-md);
  padding: var(--spacing-sm) var(--spacing-md);
  border-radius: var(--radius-sm);
  font-size: 0.875rem;
  z-index: 200;
  animation: slideIn 0.3s ease;
}

.save-toast.success {
  background: rgba(74, 222, 128, 0.2);
  color: var(--accent-green, #4ade80);
  border: 1px solid rgba(74, 222, 128, 0.3);
}

.save-toast.error {
  background: rgba(248, 113, 113, 0.2);
  color: var(--accent-red, #f87171);
  border: 1px solid rgba(248, 113, 113, 0.3);
}

@keyframes slideIn {
  from {
    opacity: 0;
    transform: translateX(20px);
  }
  to {
    opacity: 1;
    transform: translateX(0);
  }
}

/* API Key Required Dialog */
.api-key-dialog {
  background: var(--bg-secondary);
  border: 1px solid var(--border-default);
  border-radius: var(--radius-lg);
  width: 90%;
  max-width: 450px;
  box-shadow: 0 8px 32px rgba(0, 0, 0, 0.4);
}

.api-key-dialog .dialog-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: var(--spacing-md) var(--spacing-lg);
  border-bottom: 1px solid var(--border-subtle);
}

.api-key-dialog .dialog-header h3 {
  margin: 0;
  font-size: 1.125rem;
  color: var(--text-primary);
}

.api-key-dialog .dialog-body {
  padding: var(--spacing-lg);
}

.api-key-dialog .dialog-body p {
  margin: 0 0 var(--spacing-md);
  color: var(--text-secondary);
  line-height: 1.5;
}

.api-key-dialog .dialog-body p:last-child {
  margin-bottom: 0;
}

.api-key-dialog .hint {
  font-size: 0.875rem;
  color: var(--text-muted);
}

.api-key-dialog .hint a {
  color: var(--accent-primary);
  text-decoration: none;
}

.api-key-dialog .hint a:hover {
  text-decoration: underline;
}

.api-key-dialog .dialog-footer {
  display: flex;
  justify-content: flex-end;
  gap: var(--spacing-sm);
  padding: var(--spacing-md) var(--spacing-lg);
  border-top: 1px solid var(--border-subtle);
}
</style>
