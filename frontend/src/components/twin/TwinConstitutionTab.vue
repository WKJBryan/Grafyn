<template>
  <section class="tab-panel">
    <div class="panel-header">
      <div>
        <h2>Constitution</h2>
        <span>The value rules the twin reasons from — {{ twinStore.groupedConstitution.length }} dimensions</span>
      </div>
      <button
        class="btn btn-secondary btn-sm"
        @click="twinStore.activeTab = 'setup'"
      >
        Setup
      </button>
    </div>

    <div
      v-if="twinStore.constitutionItems.length === 0"
      class="empty-panel"
    >
      No constitution items yet. Run Constitution to infer them from records and decisions.
    </div>
    <section
      v-for="group in twinStore.groupedConstitution"
      :key="group.dimension"
      class="dimension-section"
    >
      <h3>{{ dimensionLabel(group.dimension) }}</h3>
      <article
        v-for="item in group.items"
        :key="item.id"
        class="constitution-card"
      >
        <div class="card-topline">
          <span class="status-pill">{{ statusLabel(item.status) }}</span>
          <span>{{ formatPercent(item.confidence) }} confidence</span>
          <span>{{ item.evidence_refs?.length || 0 }} evidence</span>
          <span>{{ constitutionSourceLabel(item) }}</span>
        </div>
        <p>{{ item.claim }}</p>
        <div
          v-if="constitutionEvidenceLabels(item).length"
          class="source-row"
        >
          <span
            v-for="label in constitutionEvidenceLabels(item)"
            :key="`${item.id}-${label}`"
          >{{ label }}</span>
        </div>
        <div
          v-if="item.scope?.length"
          class="tag-row"
        >
          <span
            v-for="scope in item.scope"
            :key="scope"
          >{{ scope }}</span>
        </div>
        <StatementDates
          :id="item.id"
          :text="item.claim"
          :dates="item"
          :state="item.status"
          :has-ended="item.has_ended"
          :copies="item.copies"
        >
          <ReviewActions
            @review="action => twinStore.reviewConstitutionItem(item.id, action)"
          />
        </StatementDates>
      </article>
    </section>

    <details
      v-if="twinStore.endedConstitutionItems.length"
      class="dimension-section"
    >
      <summary>History: {{ twinStore.endedConstitutionItems.length }} no longer true</summary>
      <article
        v-for="item in twinStore.endedConstitutionItems"
        :key="item.id"
        class="constitution-card"
      >
        <div class="card-topline">
          <span class="status-pill">{{ statusLabel(item.status) }}</span>
          <span>{{ dimensionLabel(item.dimension) }}</span>
        </div>
        <p>{{ item.claim }}</p>
        <StatementDates
          :id="item.id"
          :text="item.claim"
          :dates="item"
          :state="item.status"
          :has-ended="item.has_ended"
          :copies="item.copies"
        >
          <ReviewActions
            @review="action => twinStore.reviewConstitutionItem(item.id, action)"
          />
        </StatementDates>
      </article>
    </details>
  </section>
</template>

<script setup>
import { useTwinStore } from '@/stores/twin'
import {
  dimensionLabel,
  statusLabel,
  formatPercent,
  constitutionSourceLabel,
  constitutionEvidenceLabels
} from '@/utils/twinFormat'
import ReviewActions from './ReviewActions.vue'
import StatementDates from './StatementDates.vue'

const twinStore = useTwinStore()
</script>
