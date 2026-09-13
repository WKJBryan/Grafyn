<template>
  <BaseModal
    v-if="!hidden"
    max-width="600px"
    :show-close="false"
    @close="$emit('cancel')"
  >
    <template #header>
      <h3>{{ branchContext ? 'Branch Prompt' : 'New Prompt' }}</h3>
      <button
        class="close-btn"
        @click="$emit('cancel')"
      >
        <GIcon
          name="x"
          :size="14"
        />
      </button>
    </template>

    <!-- Branch Context Banner -->
    <div
      v-if="branchContext"
      class="branch-context"
    >
      <GIcon
        name="git-branch"
        :size="16"
        class="branch-icon"
      />
      <span class="branch-text">
        Branching from <strong>{{ branchContext.parentContent?.model?.split('/').pop() || 'response' }}</strong>
      </span>
    </div>

    <div class="form-group prompt-type-group">
      <label>Type</label>
      <div class="segmented-control">
        <button
          type="button"
          :class="{ active: promptType === 'standard' }"
          @click="setPromptType('standard')"
        >
          Prompt
        </button>
        <button
          type="button"
          :class="{ active: promptType === 'decision' }"
          @click="setPromptType('decision')"
        >
          Decision
        </button>
      </div>
    </div>

    <div class="form-group">
      <label for="prompt">{{ promptLabel }}</label>
      <textarea
        id="prompt"
        v-model="prompt"
        :placeholder="promptPlaceholder"
        rows="4"
        class="prompt-input"
        @keydown.ctrl.enter="handleSubmit"
      />
    </div>

    <div
      v-if="promptType === 'decision'"
      class="decision-fields"
    >
      <div class="form-group">
        <label for="decisionOptions">Options</label>
        <textarea
          id="decisionOptions"
          v-model="decisionOptionsText"
          placeholder="A) Accept the grant&#10;B) Negotiate the scope&#10;C) Decline the grant"
          rows="3"
          class="system-input"
        />
        <span class="field-hint">
          The concrete choices the Twin should compare before recommending.
        </span>
      </div>
      <div class="form-group">
        <label for="decisionStakes">Stakes</label>
        <input
          id="decisionStakes"
          v-model="decisionStakes"
          type="text"
          class="text-input"
          placeholder="What changes if this goes right or wrong?"
        >
        <span class="field-hint">
          What is materially at risk, gained, delayed, or protected.
        </span>
      </div>
      <div class="form-group">
        <label for="decisionLeaning">Initial Leaning</label>
        <input
          id="decisionLeaning"
          v-model="decisionInitialLeaning"
          type="text"
          class="text-input"
          placeholder="Optional current leaning"
        >
        <span class="field-hint">
          Your starting bias, so the Twin can test it instead of blindly echoing it.
        </span>
      </div>
      <div class="form-group">
        <label for="decisionReviewDate">Review Date</label>
        <input
          id="decisionReviewDate"
          v-model="decisionReviewDate"
          type="date"
          class="text-input"
        >
        <span class="field-hint">
          When to revisit the outcome or check if the decision held up.
        </span>
      </div>
    </div>

    <div
      v-if="allowSystemPrompt"
      class="form-group checkbox-group"
    >
      <label class="checkbox-label">
        <input
          v-model="showSystemPrompt"
          type="checkbox"
        >
        <span>Add system prompt</span>
      </label>
      <textarea
        v-if="showSystemPrompt"
        v-model="systemPrompt"
        placeholder="Optional system prompt..."
        rows="2"
        class="system-input"
      />
    </div>

    <RuntimeModelPicker
      v-model="selectedModels"
      v-model:provider="selectedTwinProvider"
      :endpoint="ollamaEndpoint"
      :api-models="models"
      :api-available="openRouterConfigured"
      @validity-change="runtimeValid = $event"
    >
      <template #api-models>
        <ModelSelector
          v-model="selectedModels" :models="models" :presets="presets"
          @create-preset="emit('create-preset', $event)"
          @update-preset="emit('update-preset', $event)"
          @delete-preset="emit('delete-preset', $event)"
        />
      </template>
    </RuntimeModelPicker>

    <div class="thinking-config">
      <div class="form-group">
        <label for="temperature">Temperature: {{ temperature }}</label>
        <input
          id="temperature"
          v-model.number="temperature"
          type="range"
          min="0"
          max="2"
          step="0.1"
          class="slider"
        >
      </div>

      <div class="form-group">
        <label for="reasoningEffort">Thinking level: {{ reasoningEffortLabel }}</label>
        <input
          id="reasoningEffort"
          v-model.number="reasoningEffortIndex"
          type="range"
          min="0"
          :max="reasoningEffortOptions.length - 1"
          step="1"
          class="slider"
        >
        <div class="reasoning-scale">
          <span
            v-for="option in reasoningEffortOptions"
            :key="option.value"
          >{{ option.label }}</span>
        </div>
        <p class="reasoning-hint">
          Higher reasoning may cost more and only affects models/providers that support reasoning.
        </p>
      </div>
    </div>

    <!-- Context Mode Selector (always visible) -->
    <div class="form-group context-mode-group">
      <label for="contextMode">Context Mode</label>
      <select
        id="contextMode"
        v-model="contextMode"
        class="select-input"
      >
        <option value="knowledge_search">
          Vault Notes (relevant notes)
        </option>
        <option value="twin">
          Twin (notes + user records)
        </option>
        <option value="none">
          None (no additional context)
        </option>
        <option
          v-if="branchContext"
          value="full_history"
        >
          Full History (all previous turns)
        </option>
        <option
          v-if="branchContext"
          value="compact"
        >
          Compact (compiled memory + recent)
        </option>
      </select>
      <span class="context-mode-hint">
        {{ contextModeHints[contextMode] }}
      </span>
    </div>

    <div
      v-if="contextMode === 'twin'"
      class="form-group twin-mode-group"
    >
      <label>Twin Answer Mode</label>
      <div class="segmented-control">
        <button
          type="button"
          :class="{ active: twinAnswerMode === 'advisor' }"
          @click="twinAnswerMode = 'advisor'"
        >
          Advisor
        </button>
        <button
          type="button"
          :class="{ active: twinAnswerMode === 'simulation' }"
          @click="twinAnswerMode = 'simulation'"
        >
          Simulation
        </button>
      </div>
      <span class="context-mode-hint">
        {{ twinModeHints[twinAnswerMode] }}
      </span>
      <div
        v-if="needsInlineTwinIdentity"
        class="inline-identity-fields"
      >
        <strong>Twin Identity</strong>
        <label for="inlineTwinName">
          <span>Who should this twin be?</span>
          <input
            id="inlineTwinName"
            v-model="inlineTwinName"
            type="text"
            placeholder="Name"
          >
        </label>
        <label for="inlineTwinRole">
          <span>What work or role should this twin reason from?</span>
          <input
            id="inlineTwinRole"
            v-model="inlineTwinRole"
            type="text"
            placeholder="Role / context"
          >
        </label>
      </div>
      <span class="context-mode-hint">
        Selected notes and records use the provider and model selected above.
      </span>
    </div>

    <div
      class="web-search-hint"
      :class="{ disabled: !resolvedWebSearch }"
    >
      <GIcon
        name="globe"
        :size="14"
        class="hint-icon"
      />
      <span class="hint-text">{{ webSearchHint }}</span>
    </div>

    <div
      v-if="selectedModels.length > 0"
      class="advanced-toggle"
      @click="showAdvanced = !showAdvanced"
    >
      <span>Context Budget</span>
      <GIcon
        name="chevron-down"
        :size="14"
        class="toggle-icon"
        :style="{ transform: showAdvanced ? 'rotate(180deg)' : 'rotate(0)' }"
      />
    </div>

    <div
      v-if="showAdvanced && selectedModels.length > 0"
      class="advanced-options"
    >
      <!-- Context Budget Display -->
      <div
        v-if="selectedModels.length > 0"
        class="form-group"
      >
        <ContextBudgetDisplay
          :current-tokens="currentTokens"
          :max-tokens="maxContextTokens"
        />
      </div>
    </div>

    <button class="btn btn-secondary" :disabled="!prompt.trim() || !runtimeValid || reviewing || !sessionId" @click="reviewContext">
      {{ reviewing ? 'Preparing context…' : 'Review context' }}
    </button>
    <p v-if="reviewError" role="alert">{{ reviewError }}</p>
    <ContextReceiptView v-if="prepared" :receipt="prepared.receipt" />

    <template #footer>
      <button
        class="btn btn-secondary"
        @click="$emit('cancel')"
      >
        Cancel
      </button>
      <button
        class="btn btn-primary"
        :disabled="!canSubmit"
        @click="handleSubmit"
      >
        {{ submitLabel }}
      </button>
    </template>
  </BaseModal>
</template>

<script setup>
import { ref, computed, watch } from 'vue'
import RuntimeModelPicker from './RuntimeModelPicker.vue'
import ContextReceiptView from './ContextReceiptView.vue'
import { promptRequest, rememberRuntime } from './promptRequest'
import { canvas as canvasApi } from '@/api/client'
import BaseModal from '@/components/BaseModal.vue'
import ModelSelector from './ModelSelector.vue'
import ContextBudgetDisplay from './ContextBudgetDisplay.vue'
import GIcon from '@/components/ui/GIcon.vue'
import { detectWebSearch } from '@/composables/useWebSearchDetection'

const props = defineProps({
  hidden: Boolean,
  sessionId: { type: String, default: '' },
  contextRevision: { type: String, default: '' },
  initialPrompt: { type: String, default: '' },
  runtimeChoice: { type: Object, default: null },
  ollamaEndpoint: { type: String, default: 'http://localhost:11434' },
  synthesisSources: { type: Array, default: () => [] },
  models: {
    type: Array,
    default: () => []
  },
  presets: {
    type: Array,
    default: () => []
  },
  branchContext: {
    type: Object,
    default: null
  },
  smartWebSearch: {
    type: Boolean,
    default: true
  },
  openRouterConfigured: {
    type: Boolean,
    default: true
  },
  twinLlmProvider: {
    type: String,
    default: 'openrouter'
  },
  ollamaModel: {
    type: String,
    default: ''
  },
  twinIdentity: {
    type: Object,
    default: () => ({ name: '', role: '' })
  }
})

const emit = defineEmits(['submit', 'cancel', 'create-preset', 'update-preset', 'delete-preset'])

// Form state
const prompt = ref(props.initialPrompt)
const systemPrompt = ref('')
const showSystemPrompt = ref(false)
const selectedModels = ref([...(props.runtimeChoice?.models || (props.ollamaModel ? [props.ollamaModel] : []))])
const runtimeValid = ref(false)
const prepared = ref(null)
const reviewing = ref(false)
const reviewError = ref('')
let previewVersion = 0
const temperature = ref(0.7)
const reasoningEffortIndex = ref(0)
const showAdvanced = ref(false)
const contextMode = ref('none')
const twinAnswerMode = ref('simulation')
const selectedTwinProvider = ref(props.runtimeChoice?.provider || (props.ollamaModel ? 'ollama' : 'openrouter'))
const promptType = ref('standard')
const decisionOptionsText = ref('')
const decisionStakes = ref('')
const decisionInitialLeaning = ref('')
const decisionReviewDate = ref('')
const inlineTwinName = ref('')
const inlineTwinRole = ref('')

const searchDetection = computed(() => detectWebSearch(prompt.value))
const usingLocalTwinRuntime = computed(() => selectedTwinProvider.value === 'ollama')
const hasTwinIdentity = computed(() =>
  Boolean(props.twinIdentity?.name?.trim() && props.twinIdentity?.role?.trim())
)
const hasInlineTwinIdentity = computed(() =>
  Boolean(inlineTwinName.value.trim() && inlineTwinRole.value.trim())
)
const requiresTwinIdentity = computed(() =>
  contextMode.value === 'twin' && twinAnswerMode.value === 'simulation'
)
const needsInlineTwinIdentity = computed(() =>
  requiresTwinIdentity.value && !hasTwinIdentity.value
)
const resolvedWebSearch = computed(() => (
  !usingLocalTwinRuntime.value &&
  props.openRouterConfigured &&
  props.smartWebSearch &&
  searchDetection.value.shouldSearch
))
const webSearchHint = computed(() => {
  if (usingLocalTwinRuntime.value) {
    return 'Live web search is off. This prompt and its context stay with the selected Ollama runtime.'
  }

  if (!props.openRouterConfigured) {
    return 'Live web search is off because OpenRouter is not configured.'
  }

  if (!props.smartWebSearch) {
    return 'Live web search is off for this prompt. Enable Canvas Web Search in Settings to use live sources.'
  }

  if (!prompt.value.trim()) {
    return 'Live web search turns on automatically for prompts that look freshness-sensitive or explicitly ask for research.'
  }

  if (searchDetection.value.shouldSearch) {
    return `Live web search will run for this prompt (${searchDetection.value.reason}).`
  }

  return 'This prompt looks self-contained, so live web search will stay off.'
})

// Context mode descriptions
const contextModeHints = {
  none: 'No additional context - just your prompt',
  knowledge_search: 'Vault notes, pinned notes, and compiled session memory when you are branching.',
  twin: 'Retrieves relevant notes plus approved user records and relevant candidate records from Twin Review, plus session memory when branching.',
  full_history: 'Include all conversation turns from the parent chain, prefixed with compiled session memory when available.',
  compact: 'Compiled session state plus the last two turns. Older transcript is summarized, not cut mid-sentence.'
}

const twinModeHints = {
  advisor: 'Structured Reflection Card for decision support, evidence review, and debugging.',
  simulation: 'First-person configured twin simulation grounded in reviewed identity and evidence.'
}

const reasoningEffortOptions = [
  { label: 'None', value: 'none' },
  { label: 'Minimal', value: 'minimal' },
  { label: 'Low', value: 'low' },
  { label: 'Medium', value: 'medium' },
  { label: 'High', value: 'high' },
  { label: 'XHigh', value: 'xhigh' }
]

// Computed
const canSubmit = computed(() => {
  if (!prompt.value.trim()) return false
  if (props.synthesisSources.length && selectedModels.value.length !== 1) return false
  if (needsInlineTwinIdentity.value && !hasInlineTwinIdentity.value) return false
  return runtimeValid.value && selectedModels.value.length > 0 && !reviewing.value && !prepared.value?.receipt?.error
})

const promptLabel = computed(() => promptType.value === 'decision' ? 'Decision' : 'Prompt')

const promptPlaceholder = computed(() => promptType.value === 'decision'
  ? 'What decision are you making?'
  : 'Enter your prompt...')

const allowSystemPrompt = computed(() => promptType.value === 'standard')

const decisionOptions = computed(() => decisionOptionsText.value
  .split('\n')
  .map(option => option.trim())
  .filter(Boolean))

const decisionMetadata = computed(() => {
  if (promptType.value !== 'decision') return null

  return {
    decision: prompt.value.trim(),
    options: decisionOptions.value,
    stakes: decisionStakes.value.trim() || null,
    initial_leaning: decisionInitialLeaning.value.trim() || null,
    review_date: decisionReviewDate.value || null
  }
})

const submitLabel = computed(() => {
  const subject = promptType.value === 'decision'
    ? (twinAnswerMode.value === 'advisor' ? 'Create Reflection Card' : 'Run Decision Mirror')
    : 'Send'
  const modelCount = selectedModels.value.length
  return `${subject} (${modelCount} model${modelCount !== 1 ? 's' : ''})`
})

// Token counting for context budget
const estimatedTokens = computed(() => {
  // Estimate tokens: ~4 characters per token for English text
  const charsPerToken = 4

  // Count tokens from prompt
  let totalChars = prompt.value?.length || 0

  // Count tokens from system prompt if present
  if (showSystemPrompt.value) {
    totalChars += systemPrompt.value?.length || 0
  }

  // Estimate context tokens based on mode
  const contextMultiplier = {
    none: 1.0,          // No additional context
    knowledge_search: 1.3,  // Knowledge search results
    twin: 1.6,              // Notes + twin records
    full_history: 1.5,  // Include conversation history
    compact: 1.2        // Compact summary
  }
  const multiplier = contextMultiplier[contextMode.value] || 1.0
  totalChars *= multiplier

  return Math.ceil(totalChars / charsPerToken)
})

const maxContextTokens = computed(() => {
  // Get the first selected model's context limit
  const firstModelId = selectedModels.value[0]
  if (usingLocalTwinRuntime.value) return 4096
  if (!firstModelId) return 4096

  const model = props.models.find(m => m.id === firstModelId)
  return model?.context_length || 4096
})

const currentTokens = computed(() => estimatedTokens.value)
const reasoningEffort = computed(() => reasoningEffortOptions[reasoningEffortIndex.value]?.value || 'none')
const reasoningEffortLabel = computed(() => reasoningEffortOptions[reasoningEffortIndex.value]?.label || 'None')

// Methods
function setPromptType(type) {
  promptType.value = type
}

watch(promptType, (type) => {
  if (type === 'decision') {
    contextMode.value = 'twin'
    twinAnswerMode.value = 'simulation'
    temperature.value = Math.min(temperature.value, 0.5)
    showSystemPrompt.value = false
    systemPrompt.value = ''
  }
})

function handleSubmit() {
  if (!canSubmit.value) return
  const twinIdentitySetup = needsInlineTwinIdentity.value
    ? {
        twin_name: inlineTwinName.value.trim(),
        twin_role: inlineTwinRole.value.trim()
      }
    : null

  rememberRuntime(selectedTwinProvider.value, selectedModels.value)
  emit('submit', {
    prompt: prompt.value.trim(),
    promptType: promptType.value,
    decisionMetadata: decisionMetadata.value,
    models: [...selectedModels.value],
    systemPrompt: allowSystemPrompt.value && showSystemPrompt.value ? systemPrompt.value.trim() : null,
    temperature: temperature.value,
    reasoningEffort: reasoningEffort.value,
    contextMode: contextMode.value,
    twinAnswerMode: twinAnswerMode.value,
    twinLlmProvider: null,
    runtimeProvider: selectedTwinProvider.value,
    preparedContextId: prepared.value?.id || null,
    synthesisSources: props.synthesisSources,
    webSearch: resolvedWebSearch.value,
    twinIdentitySetup
  })
}

function inputSnapshot() {
  return {
    prompt: prompt.value.trim(), models: [...selectedModels.value],
    promptType: promptType.value, decisionMetadata: decisionMetadata.value,
    systemPrompt: allowSystemPrompt.value && showSystemPrompt.value ? systemPrompt.value.trim() : null,
    temperature: temperature.value, reasoningEffort: reasoningEffort.value,
    contextMode: contextMode.value, twinAnswerMode: twinAnswerMode.value,
    runtimeProvider: selectedTwinProvider.value, webSearch: resolvedWebSearch.value,
    parentTileId: props.branchContext?.parentTileId,
    parentModelId: props.branchContext?.parentModelId,
    parentDebateId: props.branchContext?.parentDebateId,
    synthesisSources: props.synthesisSources
  }
}
watch(() => JSON.stringify([inputSnapshot(), props.contextRevision, props.sessionId, props.ollamaEndpoint]), () => {
  previewVersion++
  prepared.value = null
  reviewError.value = ''
  reviewing.value = false
})
async function reviewContext() {
  const version = ++previewVersion
  reviewing.value = true
  reviewError.value = ''
  try {
    const result = await canvasApi.preparePrompt(props.sessionId, promptRequest(inputSnapshot()))
    if (version === previewVersion) prepared.value = result
  } catch (error) {
    if (version === previewVersion) reviewError.value = String(error?.message || error)
  } finally {
    if (version === previewVersion) reviewing.value = false
  }
}
</script>

<style scoped>
/* Animation overrides — BaseModal provides the overlay/modal structure */
:deep(.base-modal-overlay) {
  backdrop-filter: blur(8px);
  background: rgba(0, 0, 0, 0.7);
}

:deep(.base-modal) {
  max-height: 90vh;
}

:deep(.base-modal__body) {
  display: flex;
  flex-direction: column;
  gap: var(--spacing-md);
}

.close-btn {
  width: 32px;
  height: 32px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  border-radius: var(--radius-sm);
  font-size: 1rem;
  display: flex;
  align-items: center;
  justify-content: center;
}

.close-btn:hover {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.branch-context {
  display: flex;
  align-items: center;
  gap: var(--spacing-sm);
  padding: var(--spacing-sm) var(--spacing-lg);
  background: rgba(124, 92, 255, 0.1);
  border-bottom: 1px solid rgba(124, 92, 255, 0.2);
  color: var(--accent-primary);
  font-size: 0.875rem;
  margin: calc(-1 * var(--spacing-lg));
  margin-bottom: 0;
}

.branch-icon {
  font-size: 1rem;
}

.branch-text strong {
  color: var(--text-primary);
}

.form-group {
  display: flex;
  flex-direction: column;
  gap: var(--spacing-xs);
}

.form-group label {
  font-size: 0.875rem;
  color: var(--text-secondary);
  display: flex;
  align-items: center;
  gap: var(--spacing-sm);
}

.checkbox-group {
  align-items: flex-start;
}

.checkbox-label {
  display: inline-flex;
  align-items: center;
  gap: var(--spacing-sm);
  cursor: pointer;
  white-space: nowrap;
  font-size: 0.8125rem;
  color: var(--text-secondary);
}

.checkbox-label input[type="checkbox"] {
  margin: 0;
  flex-shrink: 0;
  width: 16px;
  height: 16px;
  accent-color: var(--accent-primary);
}

.prompt-input,
.system-input,
.text-input,
.inline-identity-fields input {
  width: 100%;
  padding: var(--spacing-sm);
  background: var(--bg-tertiary);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  color: var(--text-primary);
  font-size: 0.875rem;
  font-family: inherit;
}

.prompt-input,
.system-input {
  resize: vertical;
}

.prompt-input:focus,
.system-input:focus,
.text-input:focus,
.inline-identity-fields input:focus {
  border-color: var(--accent-primary);
  outline: none;
  box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent-primary) 30%, transparent);
}

.prompt-input {
  min-height: 100px;
}

.decision-fields {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: var(--spacing-md);
  padding: var(--spacing-md);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  background: color-mix(in srgb, var(--bg-tertiary) 70%, transparent);
}

.decision-fields .form-group:first-child {
  grid-column: 1 / -1;
}

.field-hint {
  display: block;
  font-size: 0.72rem;
  line-height: 1.35;
  color: var(--text-muted);
}

.thinking-config {
  display: flex;
  flex-direction: column;
  gap: var(--spacing-md);
  padding: var(--spacing-md);
  background: var(--bg-tertiary);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
}

.local-model-panel {
  padding: var(--spacing-sm);
  background: var(--bg-tertiary);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
}

.local-model-panel span {
  color: var(--text-primary);
  font-size: 0.875rem;
}

.local-model-panel.error {
  border-color: var(--color-error, #ef4444);
}

.local-model-panel.error span {
  color: var(--color-error, #ef4444);
}

.advanced-toggle {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: var(--spacing-sm);
  background: var(--bg-tertiary);
  border-radius: var(--radius-sm);
  cursor: pointer;
  font-size: 0.875rem;
  color: var(--text-secondary);
}

.advanced-toggle:hover {
  background: var(--bg-hover);
}

.toggle-icon {
  font-weight: 600;
  transition: transform var(--transition-fast);
  display: inline-flex;
}

.advanced-options {
  padding: var(--spacing-md);
  background: var(--bg-tertiary);
  border-radius: var(--radius-sm);
}

.slider {
  width: 100%;
  accent-color: var(--accent-primary);
}

.reasoning-scale {
  display: grid;
  grid-template-columns: repeat(6, minmax(0, 1fr));
  gap: var(--spacing-xs);
  font-size: 0.7rem;
  color: var(--text-muted);
  text-align: center;
}

.reasoning-hint {
  margin: 0;
  font-size: 0.75rem;
  color: var(--text-muted);
  line-height: 1.35;
}

.context-mode-group {
  margin-top: var(--spacing-md);
}

.select-input {
  width: 100%;
  padding: var(--spacing-sm);
  background: var(--bg-secondary);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  color: var(--text-primary);
  font-size: 0.875rem;
  cursor: pointer;
}

.select-input:focus {
  border-color: var(--accent-primary);
  outline: none;
}

.context-mode-hint {
  display: block;
  margin-top: var(--spacing-xs);
  font-size: 0.75rem;
  color: var(--text-muted);
}

.identity-warning {
  color: var(--accent-red);
}

.inline-identity-fields {
  display: grid;
  gap: var(--spacing-sm);
  padding: var(--spacing-sm);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  background: color-mix(in srgb, var(--bg-tertiary) 75%, transparent);
}

.inline-identity-fields strong {
  color: var(--text-primary);
  font-size: 0.875rem;
}

.inline-identity-fields label {
  display: grid;
  gap: var(--spacing-xs);
}

.inline-identity-fields label span {
  color: var(--text-secondary);
  font-size: 0.78rem;
}

.segmented-control,
.runtime-toggle {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 2px;
  padding: 2px;
  background: var(--bg-primary);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
}

.segmented-control button,
.runtime-toggle button {
  border: none;
  border-radius: calc(var(--radius-sm) - 2px);
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  font-size: 0.8125rem;
  font-weight: 600;
  min-height: 32px;
}

.segmented-control button.active,
.runtime-toggle button.active {
  background: var(--accent-primary);
  color: white;
}

.runtime-toggle button:disabled {
  cursor: not-allowed;
  opacity: 0.55;
}

.web-search-hint {
  display: flex;
  align-items: center;
  gap: var(--spacing-sm);
  padding: var(--spacing-xs) var(--spacing-sm);
  background: color-mix(in srgb, var(--accent-cyan, #06b6d4) 10%, transparent);
  border: 1px solid color-mix(in srgb, var(--accent-cyan, #06b6d4) 25%, transparent);
  border-radius: var(--radius-sm);
  font-size: 0.8125rem;
  color: var(--accent-cyan, #06b6d4);
}

.web-search-hint.disabled {
  color: var(--text-secondary);
  background: color-mix(in srgb, var(--bg-tertiary) 72%, transparent);
  border-color: color-mix(in srgb, var(--bg-tertiary) 82%, transparent);
}

.hint-icon {
  font-size: 0.875rem;
  flex-shrink: 0;
}

.hint-text {
  flex: 1;
}

.btn {
  padding: 8px 16px;
  border-radius: var(--radius-sm);
  font-size: 0.875rem;
  cursor: pointer;
  transition: all 0.15s;
  border: none;
}

.btn-secondary {
  background: var(--bg-tertiary);
  color: var(--text-secondary);
  border: 1px solid var(--border-subtle);
}

.btn-secondary:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}

.btn-primary {
  background: var(--accent-primary);
  color: white;
}

.btn-primary:hover:not(:disabled) {
  filter: brightness(1.1);
}

.btn-primary:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>
