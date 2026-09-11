<template>
  <div class="mini-graph">
    <GraphView
      :width="300"
      :height="250"
      :show-settings="false"
      :refresh-key="refreshKey" :evidence-data="evidenceData" @edge-click="$emit('edge-click', $event)"
      @node-click="handleNodeClick"
    />
  </div>
</template>

<script setup>
import GraphView from './GraphView.vue'

defineProps({ evidenceData: { type: Object, default: null },
  refreshKey: {
    type: Number,
    default: 0
  }
})

const emit = defineEmits(['navigate', 'edge-click'])

function handleNodeClick(noteId) {
  emit('navigate', noteId)
}
</script>

<style scoped>
.mini-graph {
  width: 100%;
  height: 250px;
  border-radius: var(--radius-md);
  overflow: hidden;
  border: 1px solid var(--bg-tertiary);
  background: var(--bg-primary);
}
</style>
