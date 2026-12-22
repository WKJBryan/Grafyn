<template>
  <button
    v-if="versions.length > 0"
    ref="opener"
    type="button"
    class="btn btn-ghost"
    aria-haspopup="dialog"
    @click="open"
  >
    Earlier versions
  </button>
  <Teleport to="body">
    <BaseModal
      v-if="isOpen"
      title="Earlier versions"
      max-width="900px"
      width="100%"
      role="dialog"
      aria-modal="true"
      aria-label="Earlier versions"
      @close="close"
      @keydown.esc.stop="close"
    >
      <div class="note-versions">
        <ul
          ref="list"
          class="note-versions__list"
        >
          <li
            v-for="item in versions"
            :key="item.version"
          >
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              :aria-current="item.version === chosen ? 'true' : undefined"
              @click="choose(item.version)"
            >
              {{ formatDate(item.written_at) }}
            </button>
          </li>
        </ul>
        <div
          class="note-versions__text"
          role="region"
          aria-label="Text of the chosen version"
          tabindex="0"
          v-html="renderMarkdown(text)"
        />
      </div>
    </BaseModal>
  </Teleport>
</template>

<script setup>
import { nextTick, ref, watch } from 'vue'
import BaseModal from '@/components/BaseModal.vue'
import { notes } from '@/api/client'
import { useToast } from '@/composables/useToast'
import { renderMarkdown } from '@/utils/markdown'
import { formatDate } from '@/utils/twinFormat'

const props = defineProps({
  noteId: { type: String, required: true }
})

const toast = useToast()
const versions = ref([])
const isOpen = ref(false)
const chosen = ref('')
const text = ref('')
const opener = ref(null)
const list = ref(null)

watch(() => props.noteId, async (noteId) => {
  isOpen.value = false
  versions.value = []
  try {
    const found = await notes.versions(noteId)
    if (noteId === props.noteId) versions.value = found
  } catch (error) {
    console.error('Failed to list earlier versions:', error)
  }
}, { immediate: true })

async function open() {
  isOpen.value = true
  choose(versions.value[0].version)
  await nextTick()
  list.value.querySelector('button').focus()
}

function close() {
  isOpen.value = false
  opener.value.focus()
}

async function choose(version) {
  const noteId = props.noteId
  const isCurrent = () => chosen.value === version && noteId === props.noteId
  chosen.value = version
  text.value = ''
  try {
    const found = await notes.version(noteId, version)
    if (isCurrent()) text.value = found
  } catch (error) {
    console.error('Failed to open the earlier version:', error)
    if (isCurrent()) toast.error('Could not open this version')
  }
}
</script>

<style scoped>
.note-versions {
  display: flex;
  gap: var(--spacing-md);
  height: 60vh;
}

.note-versions__list {
  flex-shrink: 0;
  margin: 0;
  padding: 0;
  list-style: none;
  overflow-y: auto;
}

.note-versions__list button {
  width: 100%;
}

.note-versions__list [aria-current] {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.note-versions__text {
  flex: 1;
  min-width: 0;
  overflow: auto;
  overflow-wrap: anywhere;
  line-height: 1.6;
}
</style>
