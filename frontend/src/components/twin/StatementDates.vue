<template>
  <div class="statement-dates">
    <small>{{ datesLine }}</small>
    <template v-if="hasEnded">
      <small v-if="last?.replaced_by">Replaced by: {{ replacementText }}</small>
      <small v-if="last?.why">Why: {{ last.why }}</small>
    </template>

    <div
      v-if="!isRejected"
      class="record-actions"
    >
      <button
        :aria-expanded="open"
        @click="toggle"
      >
        Changed…
      </button>
    </div>

    <form
      v-if="open"
      class="changed-form"
      @submit.prevent="save"
    >
      <div
        class="changed-choices"
        role="radiogroup"
        aria-label="What changed"
      >
        <label
          v-for="option in choices"
          :key="option.kind"
        >
          <input
            v-model="kind"
            type="radio"
            :name="`changed-${id}`"
            :value="option.kind"
          >
          {{ option.label }}
        </label>
      </div>

      <label
        v-if="kind === 'still_true'"
        class="outcome-field"
      >
        <span>True since</span>
        <input
          v-model="since"
          type="date"
          max="9999-12-31"
        >
      </label>
      <label
        v-else
        class="outcome-field"
      >
        <span>{{ kind === 'replaced' ? 'Changed on' : 'Stopped being true on' }}</span>
        <input
          v-model="until"
          type="date"
          max="9999-12-31"
        >
      </label>
      <small>Leave the date empty if you don't know it.</small>
      <small v-if="kind === 'still_true' && last?.ended">
        This also takes away the end date, the reason and the replacement you gave before.
      </small>

      <template v-if="kind === 'replaced'">
        <label class="outcome-field">
          <span>What is true now</span>
          <textarea
            v-model="newText"
            rows="2"
          />
        </label>
        <label class="outcome-field">
          <span>Or pick one you already have</span>
          <select
            v-model="statementId"
            :disabled="Boolean(newText.trim())"
          >
            <option value="">
              Choose…
            </option>
            <option
              v-for="option in replacementOptions"
              :key="option.id"
              :value="option.id"
            >
              {{ option.text }}
            </option>
          </select>
        </label>
        <small v-if="isPrivate && !isSavedReplacement">The new one is kept private too.</small>
      </template>

      <label
        v-if="kind !== 'still_true'"
        class="outcome-field"
      >
        <span>What changed your mind?</span>
        <textarea
          v-model="why"
          rows="2"
          placeholder="In your own words. The twin learns how you think from this."
        />
      </label>

      <small v-if="copies">
        {{ copies }} exact {{ copies === 1 ? 'copy changes' : 'copies change' }} with it.
      </small>
      <div class="record-actions">
        <button
          type="submit"
          :disabled="saving || !canSave"
        >
          Save
        </button>
        <button
          type="button"
          @click="open = false"
        >
          Cancel
        </button>
      </div>
    </form>
    <!-- The card's review buttons: they can move the card to another list, and what is typed
         in the form would be lost. -->
    <slot v-if="!open" />
  </div>
</template>

<script setup>
import { computed, ref } from 'vue'
import { useTwinStore } from '@/stores/twin'
import { dayToIso, formatDay, isoToDay } from '@/utils/twinFormat'

const props = defineProps({
  id: { type: String, required: true },
  text: { type: String, required: true },
  // Anything with valid_from, valid_until, validity_history and created_at
  dates: { type: Object, required: true },
  state: { type: String, default: '' },
  hasEnded: { type: Boolean, default: false },
  copies: { type: Number, default: 0 }
})

const twinStore = useTwinStore()
const choices = [
  { kind: 'still_true', label: 'Still true' },
  { kind: 'no_longer_true', label: 'No longer true' },
  { kind: 'replaced', label: 'Replaced' }
]

const open = ref(false)
const saving = ref(false)
const kind = ref('no_longer_true')
const since = ref('')
const until = ref('')
const why = ref('')
const newText = ref('')
const statementId = ref('')

const last = computed(() => props.dates.validity_history?.at(-1))
const isPrivate = computed(() => ['private', 'no_train'].includes(props.state))
const isRejected = computed(() => ['rejected', 'not_me'].includes(props.state))
const isSavedReplacement = computed(() =>
  Boolean(statementId.value) && !newText.value.trim() && statementId.value === last.value?.replaced_by
)
const replacementText = computed(() =>
  twinStore.statements.find(item => item.id === last.value?.replaced_by)?.text || 'a statement that is gone'
)
const replacementOptions = computed(() => {
  const texts = new Set([props.text])
  return twinStore.statements.filter(item => {
    if (item.id === statementId.value) return true
    if (item.has_ended || item.is_rejected || texts.has(item.text)) return false
    texts.add(item.text)
    return true
  })
})
const canSave = computed(() =>
  kind.value !== 'replaced' || Boolean(newText.value.trim() || statementId.value)
)

const datesLine = computed(() => {
  const { valid_from: from, valid_until: end, created_at: saved } = props.dates
  const parts = [from ? `True from ${formatDay(from)}` : 'Start unknown']
  if (new Date(from) > new Date()) parts.push('Not used until then')
  if (end) parts.push(`${props.hasEnded ? 'Ended' : 'Ends'} ${formatDay(end)}`)
  else if (props.hasEnded) parts.push('Ended, date unknown')
  if (saved) parts.push(`Saved ${formatDay(saved)}`)
  return parts.join(' · ')
})

function toggle() {
  open.value = !open.value
  if (!open.value) return
  since.value = isoToDay(props.dates.valid_from)
  until.value = isoToDay(props.dates.valid_until)
  why.value = last.value?.why || ''
  newText.value = ''
  statementId.value = last.value?.replaced_by || ''
  kind.value = statementId.value ? 'replaced' : 'no_longer_true'
}

// A day that was not touched keeps its stored moment: in another time zone than the one it was
// typed in, the same moment reads as another day.
function dayToSend(day, stored) {
  return day === isoToDay(stored) ? stored || null : dayToIso(day)
}

async function save() {
  const reason = why.value.trim() ? why.value : null
  const text = newText.value.trim()
  const start = dayToSend(since.value, props.dates.valid_from)
  const end = dayToSend(until.value, props.dates.valid_until)
  const change = {
    still_true: () => ({ valid_from: start }),
    no_longer_true: () => ({ valid_until: end, why: reason }),
    replaced: () => ({
      changed_on: end,
      why: reason,
      new_text: text || null,
      statement_id: text ? null : statementId.value
    })
  }[kind.value]()
  saving.value = true
  const saved = await twinStore.changeStatement(props.id, { kind: kind.value, ...change })
  saving.value = false
  if (saved) open.value = false
}
</script>
