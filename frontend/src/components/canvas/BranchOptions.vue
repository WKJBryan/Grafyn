<template>
  <div class="branch-options">
    <p>{{ provider === 'ollama' ? 'Private Local' : 'API' }} · {{ selectedModels.join(', ') }}
      <button @click="changing = !changing">Change</button>
    </p>
    <RuntimeModelPicker v-if="changing" v-model="selectedModels" v-model:provider="provider"
      :api-models="models" :api-available="apiAvailable" :endpoint="endpoint" @validity-change="valid = $event" />
    <label>Context
      <select :value="draft.contextMode" @change="$emit('update-draft', { contextMode: $event.target.value })">
        <option value="full_history">Full conversation</option>
        <option value="compact">Compiled memory and recent turns</option>
        <option value="knowledge_search">Vault notes</option>
        <option value="none">No additional context</option>
      </select>
    </label>
    <button :disabled="!ready || loading" @click="review">Review context</button>
    <button :disabled="!ready || loading || !!prepared?.receipt.error" @click="send">Send branch</button>
    <p v-if="error" role="alert">{{ error }}</p>
    <ContextReceiptView v-if="prepared" :receipt="prepared.receipt" />
  </div>
</template>
<script setup>
import { computed, ref, watch } from 'vue'
import RuntimeModelPicker from './RuntimeModelPicker.vue'
import ContextReceiptView from './ContextReceiptView.vue'
import { promptRequest, rememberRuntime } from './promptRequest'
import { canvas as canvasApi } from '@/api/client'
const props = defineProps({
  activeResponse: { type: Object, default: null }, draft: { type: Object, required: true },
  sessionId: { type: String, required: true }, contextRevision: { type: String, default: '' },
  models: { type: Array, default: () => [] }, endpoint: { type: String, default: '' },
  apiAvailable: Boolean, open: Boolean
})
const emit = defineEmits(['submit', 'update-draft'])
const provider = ref('openrouter'), selectedModels = ref([]), changing = ref(false), valid = ref(true)
const prepared = ref(null), loading = ref(false), error = ref('')
let version = 0
watch(() => props.activeResponse, node => {
  provider.value = node?.runtime || 'openrouter'
  selectedModels.value = node ? [node.modelId] : []
  changing.value = false
}, { immediate: true })
const input = computed(() => ({
  prompt: props.draft.prompt?.trim(), models: selectedModels.value, runtimeProvider: provider.value,
  parentTileId: props.activeResponse?.tileId, parentModelId: props.activeResponse?.modelId,
  systemPrompt: null, contextMode: props.draft.contextMode || 'full_history', temperature: 0.7
}))
const ready = computed(() => !!input.value.prompt && selectedModels.value.length && (!changing.value || valid.value))
watch(() => JSON.stringify([input.value, props.contextRevision]), () => {
  version++; prepared.value = null; error.value = ''; loading.value = false
})
async function review() {
  const requestVersion = ++version
  loading.value = true
  try {
    const result = await canvasApi.preparePrompt(props.sessionId, promptRequest(input.value))
    if (requestVersion === version) prepared.value = result
  } catch (err) { if (requestVersion === version) error.value = String(err?.message || err) }
  finally { if (requestVersion === version) loading.value = false }
}
function send() {
  if (!ready.value) return
  if (changing.value) rememberRuntime(provider.value, selectedModels.value)
  emit('submit', { ...input.value, preparedContextId: prepared.value?.id || null })
}
</script>
<style scoped>
.branch-options { max-height: 35vh; overflow: auto; }
button, select { margin: 4px; color: var(--text-primary); background: var(--bg-primary); border: 1px solid var(--border-color); border-radius: 5px; padding: 7px 10px; font: inherit; }
button { cursor: pointer; }
button:disabled { opacity: .45; cursor: default; }
</style>
