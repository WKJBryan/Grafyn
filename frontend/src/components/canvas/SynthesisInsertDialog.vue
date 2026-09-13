<template>
  <BaseModal max-width="850px" @close="$emit('cancel')">
    <template #header><h3>Review draft before inserting</h3></template>
    <p>Edit this draft before adding it to your working note. The original response stays available on Canvas.</p>
    <p v-if="sources.length">{{ modelCount === 1 ? 'Multiple viewpoints from one model.' : `Responses from ${modelCount} different models.` }} References identify sources; they do not verify claims.</p>
    <ul v-if="sources.length">
      <li v-for="source in sources" :key="source.response_id">
        <button @click="$emit('inspect-source', source)">{{ source.model_id }} · {{ source.tile_id }}</button>
      </li>
    </ul>
    <textarea v-model="draft" aria-label="Editable synthesis draft" rows="18" />
    <p v-if="invalid.length" role="alert">Unknown source references: {{ invalid.join(', ') }}. Correct or remove them before inserting.</p>
    <template #footer>
      <button class="btn btn-secondary" @click="$emit('cancel')">Cancel</button>
      <button class="btn btn-primary" :disabled="!draft.trim() || invalid.length" @click="$emit('insert', draft)">Insert into working note</button>
    </template>
  </BaseModal>
</template>
<script setup>
import { computed, ref } from 'vue'
import BaseModal from '@/components/BaseModal.vue'
const props = defineProps({ content: { type: String, required: true }, sources: { type: Array, default: () => [] } })
defineEmits(['insert', 'cancel', 'inspect-source'])
const draft = ref(props.content)
const modelCount = computed(() => new Set(props.sources.map(source => source.model_id)).size)
const invalid = computed(() => {
  if (!props.sources.length) return []
  const known = new Set(props.sources.map(source => source.response_id))
  return [...new Set([...draft.value.matchAll(/\[SOURCE:([^\]]+)\]/g)].map(match => match[1]).filter(id => !known.has(id)))]
})
</script>
<style scoped>
textarea { width: 100%; resize: vertical; min-height: 240px; background: var(--bg-primary); color: var(--text-primary); padding: 14px; border: 1px solid var(--border-default); font: inherit; }
</style>
