<template>
  <Teleport to="body">
    <div
      v-if="pending"
      class="unsaved-overlay"
      @keydown.esc.prevent="resolve('stay')"
    >
      <div
        ref="dialog"
        class="unsaved-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="unsaved-title"
        @keydown.tab="trapFocus"
      >
        <h3 id="unsaved-title">
          Keep your unsaved changes?
        </h3>
        <p>{{ message }}</p>
        <div class="unsaved-actions">
          <button
            class="btn btn-secondary"
            @click="resolve('stay')"
          >
            Stay
          </button>
          <button
            class="btn btn-secondary"
            @click="resolve('discard')"
          >
            Discard changes
          </button>
          <button
            class="btn btn-primary"
            @click="resolve('save')"
          >
            Save and continue
          </button>
        </div>
      </div>
    </div>
  </Teleport>
</template>
<script setup>
import { nextTick, onBeforeUnmount, ref } from 'vue'
defineProps({ message: { type: String, default: 'Save your note before leaving, discard this draft, or stay here.' } })
const pending = ref(false)
const dialog = ref(null)
let previousFocus = null
let finish = null
let pendingChoice = null
function ask() {
  if (pendingChoice) return pendingChoice
  pending.value = true
  previousFocus = document.activeElement
  nextTick(() => dialog.value?.querySelector('button')?.focus())
  pendingChoice = new Promise(resolve => { finish = resolve })
  return pendingChoice
}
function resolve(choice) {
  pending.value = false
  finish?.(choice)
  finish = null
  pendingChoice = null
  if (previousFocus?.isConnected) previousFocus.focus()
}
function trapFocus(event) {
  const buttons = dialog.value?.querySelectorAll('button')
  if (!buttons?.length) return
  if (event.shiftKey && document.activeElement === buttons[0]) {
    event.preventDefault()
    buttons[buttons.length - 1].focus()
  } else if (!event.shiftKey && document.activeElement === buttons[buttons.length - 1]) {
    event.preventDefault()
    buttons[0].focus()
  }
}
onBeforeUnmount(() => resolve('stay'))
defineExpose({ ask })
</script>
<style scoped>
.unsaved-overlay { position: fixed; inset: 0; z-index: 20000; display: flex; align-items: center; justify-content: center; background: #0007; }
.unsaved-dialog { max-width: 480px; margin: 20px; padding: 24px; background: var(--bg-secondary); color: var(--text-primary); border: 1px solid var(--border-default); border-radius: 12px; }
.unsaved-actions { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 8px; margin-top: 20px; }
</style>
