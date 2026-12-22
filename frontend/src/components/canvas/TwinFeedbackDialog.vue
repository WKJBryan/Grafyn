<template>
  <BaseModal
    :title="title"
    :close-on-overlay="false"
    @close="$emit('cancel')"
  >
    <div
      ref="form"
      class="twin-feedback-form"
    >
      <p
        v-if="message"
        class="message"
      >
        {{ message }}
      </p>
      <label v-if="initialKind">
        Record kind
        <select
          v-model="kind"
          name="kind"
        >
          <option value="fact">Fact</option>
          <option value="preference">Preference</option>
          <option value="reasoning_pattern">Reasoning pattern</option>
        </select>
      </label>
      <label v-if="contentLabel">
        {{ contentLabel }}
        <textarea
          v-model="content"
          name="content"
          rows="3"
        />
      </label>
      <label>
        {{ noteLabel }}
        <textarea
          v-model="note"
          name="note"
          rows="3"
        />
      </label>
      <p
        v-if="error"
        class="error"
        role="alert"
      >
        {{ error }}
      </p>
    </div>

    <template #footer>
      <button
        class="btn btn-secondary"
        @click="$emit('cancel')"
      >
        Cancel
      </button>
      <button
        class="btn btn-primary twin-feedback-save"
        :disabled="saving || (contentLabel && !content.trim())"
        @click="$emit('submit', { kind, content: content.trim(), note: note.trim() || null })"
      >
        {{ saving ? 'Saving...' : 'Save' }}
      </button>
    </template>
  </BaseModal>
</template>

<script setup>
import { ref, onMounted, onBeforeUnmount } from 'vue'
import BaseModal from '@/components/BaseModal.vue'

const props = defineProps({
  title: { type: String, required: true },
  message: { type: String, default: '' },
  initialKind: { type: String, default: null },
  contentLabel: { type: String, default: null },
  noteLabel: { type: String, required: true },
  saving: { type: Boolean, default: false },
  error: { type: String, default: null }
})

const emit = defineEmits(['submit', 'cancel'])

const form = ref(null)
const kind = ref(props.initialKind)
const content = ref('')
const note = ref('')

function handleKeydown(e) {
  if (e.key === 'Escape') emit('cancel')
}

onMounted(() => {
  document.addEventListener('keydown', handleKeydown)
  form.value.querySelector('select, textarea').focus()
})
onBeforeUnmount(() => document.removeEventListener('keydown', handleKeydown))
</script>

<style scoped>
.twin-feedback-form {
  display: flex;
  flex-direction: column;
  gap: var(--spacing-md);
}

.twin-feedback-form label {
  display: flex;
  flex-direction: column;
  gap: var(--spacing-xs);
  color: var(--text-secondary);
  font-size: 0.875rem;
}

.message {
  margin: 0;
  color: var(--text-primary);
  white-space: pre-line;
}

.error {
  margin: 0;
  color: var(--accent-red, #f87171);
}
</style>
