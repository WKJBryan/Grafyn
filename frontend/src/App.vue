<template>
  <div id="app">
    <router-view />
    <ToastNotification />
    <Transition name="startup-splash">
      <StartupSplash
        v-if="boot.isVisible"
        :status="boot.status"
        @dismiss="boot.dismissSplash()"
      />
    </Transition>
  </div>
</template>

<script setup>
import { onBeforeUnmount, onMounted } from 'vue'
import ToastNotification from '@/components/ToastNotification.vue'
import StartupSplash from '@/components/StartupSplash.vue'
import { useBootStore } from '@/stores/boot'

const boot = useBootStore()

function handleExternalLinkClick(event) {
  let el = event.target
  while (el && el.tagName !== 'A') {
    el = el.parentElement
  }
  if (!el || event.defaultPrevented) return

  const href = el.getAttribute('href')
  if (href === null || href.startsWith('#')) return

  // Following any other link would reload the app in this window and drop unsaved text
  event.preventDefault()
  if (/^(https?:\/\/|mailto:|tel:)/i.test(href)) {
    import('@tauri-apps/plugin-shell').then(({ open }) => open(href))
  }
}

onMounted(() => {
  window.dispatchEvent(new Event('grafyn-app-mounted'))
  boot.initialize()

  if ('__TAURI_INTERNALS__' in window) {
    document.addEventListener('click', handleExternalLinkClick)
  }
})

onBeforeUnmount(() => {
  boot.cleanup()
  document.removeEventListener('click', handleExternalLinkClick)
})
</script>

<style>
/* Global styles are imported in main.js */
.startup-splash-enter-active,
.startup-splash-leave-active {
  transition: opacity 0.3s ease;
}

.startup-splash-enter-from,
.startup-splash-leave-to {
  opacity: 0;
}
</style>
