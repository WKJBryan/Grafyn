<template>
  <section class="context-receipt" aria-label="Request context">
    <p v-if="!receipt">Not recorded for this older prompt.</p>
    <template v-else>
      <strong>{{ receipt.provider === 'ollama' ? 'Private Local / Ollama' : 'API / OpenRouter' }}</strong>
      <p>{{ receipt.models?.join(', ') }}</p>
      <p v-if="receipt.destination">Destination: {{ receipt.destination }}</p>
      <p role="status">{{ statuses[receipt.status] || receipt.status }}</p>
      <p v-if="receipt.error" role="alert">{{ receipt.error }}</p>
      <p>Conversation memory: {{ receipt.includes_memory ? 'included' : 'not included' }}.</p>
      <details v-for="note in receipt.notes" :key="note.id || note.note_id">
        <summary>{{ note.title }}{{ excerpt(note)?.truncated ? ' (excerpt truncated)' : '' }}</summary>
        <pre>{{ excerpt(note)?.text ?? note.snippet }}</pre>
        <p v-if="excerpt(note)">{{ excerpt(note).included_chars }} characters included · {{ excerpt(note).selection }}</p>
      </details>
      <details v-if="receipt.memory"><summary>Conversation memory supplied</summary><pre>{{ receipt.memory }}</pre></details>
      <details>
        <summary>Exact supplied instructions and conversation</summary>
        <pre v-if="receipt.system_prompt">{{ receipt.system_prompt }}</pre>
        <div v-for="(message, index) in receipt.messages" :key="index">
          <strong>{{ message.role }}</strong>
          <pre>{{ message.content }}</pre>
        </div>
      </details>
    </template>
  </section>
</template>

<script setup>
const props = defineProps({ receipt: { type: Object, default: null } })
function excerpt(note) { return props.receipt?.note_excerpts?.find(item => item.note_id === (note.id || note.note_id)) }
const statuses = {
  not_requested: 'Additional context was not requested.',
  no_matches: 'No matching notes were found.',
  filtered: 'Retrieved results did not pass the relevance check.',
  error: 'Context retrieval failed. Review the error before sending.',
  included: 'The material below was supplied as context.'
}
</script>

<style scoped>
.context-receipt { padding: 12px; overflow-wrap: anywhere; }
details { margin: 10px 0; }
pre { white-space: pre-wrap; overflow-wrap: anywhere; max-height: 360px; overflow: auto; font: inherit; }
</style>
