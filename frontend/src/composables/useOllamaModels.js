import { computed, onMounted, onUnmounted, ref, toValue, watch } from 'vue'
import { settings } from '@/api/client'

// The endpoint is an identity token for the configured backend endpoint. This
// composable never changes settings or substitutes a model selection.
export function useOllamaModels({ enabled, endpoint }) {
  const models = ref([])
  const status = ref('idle')
  const error = ref('')
  const visible = ref(document.visibilityState !== 'hidden')
  const active = computed(() => toValue(enabled) && visible.value)
  let generation = 0
  let inFlight = false
  let refreshQueued = false
  let disposed = false
  let timer

  async function refresh() {
    if (disposed || !active.value) return
    if (inFlight) {
      refreshQueued = true
      return
    }
    const currentGeneration = generation
    const currentEndpoint = toValue(endpoint)
    inFlight = true
    if (status.value === 'idle') status.value = 'loading'
    try {
      const result = await settings.listOllamaModels()
      if (disposed || currentGeneration !== generation || currentEndpoint !== toValue(endpoint)) return
      models.value = result
      status.value = 'ready'
      error.value = ''
    } catch (cause) {
      if (disposed || currentGeneration !== generation || currentEndpoint !== toValue(endpoint)) return
      status.value = 'error'
      error.value = String(cause?.message || cause || 'Unable to reach Ollama')
    } finally {
      inFlight = false
      if (refreshQueued) {
        refreshQueued = false
        void refresh()
      }
    }
  }

  watch(() => toValue(endpoint), () => {
    generation += 1
    models.value = []
    status.value = 'idle'
    error.value = ''
    void refresh()
  }, { flush: 'sync' })
  watch(active, (value) => {
    clearInterval(timer)
    if (value) {
      void refresh()
      timer = setInterval(refresh, 3000)
    }
  }, { immediate: true, flush: 'sync' })

  function onVisibility() { visible.value = document.visibilityState !== 'hidden' }
  function onFocus() { void refresh() }
  onMounted(() => {
    document.addEventListener('visibilitychange', onVisibility)
    window.addEventListener('focus', onFocus)
  })
  onUnmounted(() => {
    disposed = true
    clearInterval(timer)
    document.removeEventListener('visibilitychange', onVisibility)
    window.removeEventListener('focus', onFocus)
  })
  return { models, status, error, refresh }
}
