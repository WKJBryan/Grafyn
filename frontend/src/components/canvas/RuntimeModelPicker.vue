<template>
  <section
    class="runtime-picker"
    aria-label="Model runtime"
  >
    <div
      v-if="!lockProvider"
      class="runtime-options"
    >
      <button
        type="button"
        class="btn btn-secondary btn-sm"
        :aria-pressed="provider === 'ollama'"
        @click="$emit('update:provider', 'ollama')"
      >
        Private Local
      </button>
      <button
        type="button"
        class="btn btn-secondary btn-sm"
        :aria-pressed="provider === 'openrouter'"
        @click="$emit('update:provider', 'openrouter')"
      >
        API
      </button>
    </div>
    <strong v-else>{{ provider === 'ollama' ? 'Private Local' : 'API' }}</strong>
    <p
      v-if="provider === 'ollama'"
      class="runtime-description"
    >
      Runs with installed Ollama models. Live web search is off.
    </p>
    <p
      v-else
      class="runtime-description"
    >
      Prompt and selected context are sent to the API provider.
    </p>
    <template v-if="provider === 'ollama'">
      <p
        v-if="status === 'loading'"
        role="status"
      >
        Checking installed models…
      </p>
      <p
        v-else-if="status === 'error'"
        role="alert"
      >
        Ollama unavailable: {{ error }}
      </p>
      <p
        v-else-if="status === 'ready' && !localModels.length"
        role="status"
      >
        No models installed in Ollama.
      </p>
      <button
        type="button"
        class="btn btn-secondary btn-sm refresh-models"
        @click="refresh"
      >
        Refresh installed models
      </button>
    </template>
    <p
      v-else-if="!apiAvailable"
      role="alert"
    >
      Configure an API key before using API models.
    </p>
    <slot
      v-if="provider === 'openrouter' && $slots['api-models']"
      name="api-models"
    />
    <template v-else>
      <div v-if="modelValue.length" class="selected-models">
        <span>Selected: {{ modelValue.join(', ') }}</span>
        <button type="button" class="btn btn-secondary btn-sm" @click="modelSearch?.focus()">
          Change
        </button>
      </div>
      <input
        ref="modelSearch"
        v-model="search"
        type="search"
        aria-label="Search models"
        placeholder="Search models"
      >
      <div
        class="runtime-model-list"
        role="group"
        aria-label="Available models"
      >
        <label
          v-for="model in filteredModels"
          :key="model.id"
          class="runtime-model-option"
        >
          <input
            type="checkbox"
            :checked="modelValue.includes(model.id)"
            :disabled="provider === 'ollama' && status !== 'ready'"
            @change="toggleModel(model.id, $event.target.checked)"
          >
          <span>{{ model.name || model.id }}</span>
        </label>
      </div>
    </template>
    <p
      v-if="missingModels.length"
      role="alert"
    >
      Selected model unavailable: {{ missingModels.join(', ') }}. Select an installed model or remove the selection.
      <button
        type="button"
        class="btn btn-secondary btn-sm"
        @click="removeMissing"
      >
        Remove unavailable selection
      </button>
    </p>
  </section>
</template>

<script setup>
import { computed, ref, watch } from 'vue'
import { useOllamaModels } from '@/composables/useOllamaModels'

const props = defineProps({
  provider: { type: String, default: 'openrouter' },
  modelValue: { type: Array, default: () => [] },
  open: { type: Boolean, default: true },
  endpoint: { type: String, default: '' },
  apiModels: { type: Array, default: () => [] },
  lockProvider: { type: Boolean, default: false },
  excludedModelIds: { type: Array, default: () => [] },
  apiAvailable: { type: Boolean, default: true }
})
const emit = defineEmits(['update:provider', 'update:modelValue', 'validity-change'])
const search = ref('')
const modelSearch = ref(null)
const { models: localModels, status, error, refresh } = useOllamaModels({
  enabled: () => props.open && props.provider === 'ollama',
  endpoint: () => props.endpoint
})
const models = computed(() => (props.provider === 'ollama' ? localModels.value : props.apiModels)
  .filter(model => !props.excludedModelIds.includes(model.id)))
const filteredModels = computed(() => models.value.filter(model =>
  `${model.name || ''} ${model.id}`.toLowerCase().includes(search.value.toLowerCase())
))
const missingModels = computed(() => {
  if (props.provider === 'ollama' && status.value !== 'ready') return []
  return props.modelValue.filter(id => !models.value.some(model => model.id === id))
})
const valid = computed(() => props.modelValue.length > 0 && !missingModels.value.length &&
  (props.provider === 'ollama' ? status.value === 'ready' : props.apiAvailable))
watch(valid, value => emit('validity-change', value), { immediate: true })
function toggleModel(id, selected) {
  emit('update:modelValue', selected ? [...new Set([...props.modelValue, id])] : props.modelValue.filter(value => value !== id))
}
function removeMissing() {
  emit('update:modelValue', props.modelValue.filter(id => !missingModels.value.includes(id)))
}
</script>

<style scoped>
.runtime-picker { display: grid; gap: 8px; }
.runtime-options { display: flex; gap: 8px; }
.runtime-options button { flex: 1; }
.runtime-options button[aria-pressed="true"] { border-color: var(--accent-primary, #4f7cff); }
.runtime-description { font-size: 12px; color: var(--text-secondary); }
.runtime-model-list { max-height: 180px; overflow-y: auto; }
.runtime-model-option { display: flex; align-items: center; justify-content: flex-start; gap: 8px; padding: 6px 0; margin: 0; }
.runtime-model-option input { width: auto; flex: 0 0 auto; margin: 0; }
.runtime-model-option span { min-width: 0; overflow-wrap: anywhere; }
.selected-models { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: 12px; }
.selected-models span { overflow-wrap: anywhere; }
.refresh-models { justify-self: start; }
</style>
