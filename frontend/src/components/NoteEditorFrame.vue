<template>
  <section
    class="editor-panel-overlay"
    :class="{ 'editor-expanded': expanded }"
    :style="expanded ? {} : { width: `${width}px` }"
    aria-label="Note workspace"
  >
    <div
      v-if="!expanded"
      class="note-resize"
      tabindex="0"
      role="separator"
      aria-label="Resize note workspace"
      aria-orientation="vertical"
      :aria-valuenow="width"
      @mousedown.prevent="startResize"
      @keydown.left.prevent="setWidth(width + 20)"
      @keydown.right.prevent="setWidth(width - 20)"
    />
    <header class="note-frame-header">
      <strong class="editor-panel-title">{{ title || 'Untitled note' }}</strong>
      <button
        class="btn btn-secondary"
        @click="expanded = !expanded"
      >
        {{ expanded ? 'Dock' : 'Expand' }}
      </button>
      <button
        class="close-btn"
        aria-label="Close note"
        @click="$emit('close')"
      >
        ×
      </button>
    </header>
    <slot />
  </section>
</template>
<script setup>
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { readerWidth } from '@/components/canvas/readerState'
defineProps({ title: { type: String, default: '' } })
defineEmits(['close'])
const width = ref(440)
const expanded = ref(window.innerWidth < 700)
function setWidth(value) { width.value = readerWidth(value, window.innerWidth) }
function clamp() { setWidth(width.value); if (window.innerWidth < 700) expanded.value = true }
let endResize = null
function startResize(event) {
  endResize?.()
  const origin = event.clientX
  const startingWidth = width.value
  const move = next => setWidth(startingWidth + origin - next.clientX)
  const stop = () => { document.removeEventListener('mousemove', move); document.removeEventListener('mouseup', stop); endResize = null }
  endResize = stop
  document.addEventListener('mousemove', move)
  document.addEventListener('mouseup', stop)
}
onMounted(() => { clamp(); window.addEventListener('resize', clamp) })
onBeforeUnmount(() => { endResize?.(); window.removeEventListener('resize', clamp) })
</script>
<style scoped>
.editor-panel-overlay { position: absolute; top: 0; right: 0; bottom: 0; max-width: calc(100vw - 40px); background: var(--bg-primary); border-left: 1px solid var(--border-default); box-shadow: -4px 0 20px #0003; display: flex; flex-direction: column; z-index: 100; min-height: 0; }
.editor-panel-overlay.editor-expanded { position: fixed; inset: 24px; max-width: none; width: auto; z-index: 500; border: 1px solid var(--border-default); border-radius: 12px; overflow: hidden; }
.note-resize { position: absolute; top: 0; bottom: 0; left: -5px; width: 10px; cursor: ew-resize; }
.note-resize:focus-visible { outline: 2px solid var(--accent-primary); }
.note-frame-header { display: flex; align-items: center; gap: 10px; padding: 12px; background: var(--bg-secondary); flex-shrink: 0; }
.note-frame-header strong { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
.close-btn { color: var(--text-primary); background: transparent; border: 0; font-size: 24px; cursor: pointer; }
:deep(.note-editor) { flex: 1; min-height: 0; }
@media (max-width: 700px) { .editor-panel-overlay.editor-expanded { inset: 8px; } }
</style>
