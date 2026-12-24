<template>
  <section class="tab-panel">
    <div class="panel-header">
      <div>
        <h2>Learned Cases</h2>
        <span>Choices you made with a reason in your own words. The twin uses a case only after you approve it.</span>
      </div>
      <select
        v-model="twinStore.selectedCaseState"
        aria-label="Show cases"
      >
        <option
          v-for="state in caseStates"
          :key="state"
          :value="state"
        >
          {{ statusLabel(state) }}
        </option>
      </select>
    </div>
    <div
      v-if="twinStore.filteredCases.length === 0"
      class="empty-panel"
    >
      No cases in this state. In Canvas, pick a debate side, rank answers, or use Matches Me or Not Me, and type why. On a Decision tile this makes a record instead.
    </div>
    <article
      v-for="item in twinStore.filteredCases"
      :key="item.id"
      class="record-card case-card"
    >
      <div class="card-topline">
        <span>{{ formatDay(item.decided_at) }}</span>
        <span>{{ item.source_title ?? 'Deleted chat' }}</span>
        <span
          v-if="item.local_only"
          class="chip"
          title="From a chat with local answers. It is never sent to OpenRouter."
        >Local only</span>
        <span
          v-if="item.is_hidden"
          class="chip chip-pending"
          title="It holds private words, or its answers may repeat something private. No prompt and no export has it."
        >Held back for privacy</span>
      </div>
      <small>{{ pickLabel(item) }}</small>
      <h3
        v-for="(quote, index) in item.picked"
        :key="index"
      >
        <small
          v-if="quote.question != null"
          class="muted"
        >Question {{ quote.question + 1 }}:</small> {{ quote.text }} <small class="muted">written by {{ quote.speaker }}</small>
      </h3>
      <dl>
        <template
          v-for="part in parts(item)"
          :key="part.label"
        >
          <dt>{{ part.label }}</dt>
          <dd
            v-for="(quote, index) in part.quotes"
            :key="index"
          >
            <small
              v-if="part.isNumbered"
              class="muted"
            >Question {{ index + 1 }}:</small> {{ quote.text }} <small
              v-if="quote.speaker"
              class="muted"
            >{{ quote.speaker }}</small>
          </dd>
        </template>
      </dl>
      <div class="record-actions">
        <button
          v-for="action in actionsFor(item)"
          :key="action.state"
          @click="twinStore.reviewCase(item.id, action.state)"
        >
          {{ action.label }}
        </button>
      </div>
    </article>
  </section>
</template>

<script setup>
import { useTwinStore } from '@/stores/twin'
import { formatDay, statusLabel } from '@/utils/twinFormat'

const caseStates = ['candidate', 'endorsed', 'private', 'no_train', 'rejected']
const actions = [
  { state: 'endorsed', label: 'Approve' },
  { state: 'private', label: 'Private' },
  { state: 'no_train', label: 'No Train' },
  { state: 'rejected', label: 'Reject' }
]
const twinStore = useTwinStore()

const actionsFor = item => actions.filter(action => action.state !== item.state)

// The option's text is a model's, so the label never puts it in the user's mouth
function pickLabel(item) {
  if (item.pick === 'debate_side' && item.picked.length === 0) return 'You picked neither side'
  return {
    debate_side: 'You picked this side',
    matches_me: 'You said this answer matches you',
    not_me: 'You said this answer does not match you',
    ranking: 'You ranked these answers, best first'
  }[item.pick]
}

function parts(item) {
  // A ranking of answers to several questions names the question of each answer
  const isNumbered = item.picked.some(quote => quote.question != null)
  return [
    { label: 'Your reason', quotes: item.reasons },
    { label: 'Situation', quotes: item.situation, isNumbered },
    { label: 'Options', quotes: item.options }
  ].filter(part => part.quotes.length > 0)
}
</script>
