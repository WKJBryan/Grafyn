<script>
// Render-function component — no template block needed since it's built with h().
import { defineComponent, h, ref, watch } from 'vue'
import {
  decisionState,
  decisionChips,
  sourceTypeLabel,
  feedbackEventLabel,
  feedbackEventNote
} from '@/utils/twinFormat'

const primitiveFields = [
  { key: 'stakes', label: 'Stakes' },
  { key: 'reversibility', label: 'Reversibility' },
  { key: 'time_horizon', label: 'Time' },
  { key: 'uncertainty', label: 'Uncertainty' },
  { key: 'agency', label: 'Agency' },
  { key: 'value_tension', label: 'Value Tension' },
  { key: 'constraint_pressure', label: 'Constraint' },
  { key: 'taste_aesthetic_pull', label: 'Taste' },
  { key: 'somatic_signal', label: 'Somatic' },
  { key: 'action_gap_risk', label: 'Gap Risk' }
]

export default defineComponent({
  name: 'DecisionRow',
  props: {
    item: { type: Object, required: true },
    highlighted: { type: Boolean, default: false },
    traceOpen: { type: Boolean, default: false }
  },
  emits: ['update-outcome'],
  setup(props, { emit }) {
    const episodeOptions = props.item.episode.options || []
    const choiceReason = ref('')
    const outcome = ref('')
    const lesson = ref('')
    const regretScore = ref('')
    const chosenSelect = ref('')
    const chosenOther = ref('')
    const correctionNote = ref('')
    // updated_at changes only for the saved row, so text typed in other rows stays
    watch(() => props.item.episode.updated_at, () => {
      const episode = props.item.episode
      const savedChoice = episode.chosen_option || ''
      const choiceInList = savedChoice && episodeOptions.includes(savedChoice)
      choiceReason.value = episode.choice_reason || ''
      outcome.value = episode.outcome || ''
      lesson.value = episode.lesson || ''
      regretScore.value = episode.regret_score ?? ''
      chosenSelect.value = choiceInList ? savedChoice : (savedChoice ? '__other__' : '')
      chosenOther.value = choiceInList ? '' : savedChoice
      correctionNote.value = episode.correction_note || ''
    }, { immediate: true })
    const resolvedChoice = () =>
      chosenSelect.value === '__other__' ? chosenOther.value.trim() : chosenSelect.value
    // The backend reads null as "no change" and an empty string as "clear"
    const textOrClear = (text, saved) => text || (saved ? '' : null)
    const ifChanged = (value, saved) => value === saved ? null : value
    const save = () => emit('update-outcome', props.item.episode.id, {
      choice_reason: textOrClear(choiceReason.value.trim(), props.item.episode.choice_reason),
      outcome: textOrClear(outcome.value.trim(), props.item.episode.outcome),
      lesson: textOrClear(lesson.value.trim(), props.item.episode.lesson),
      regret_score: regretScore.value === ''
        ? null
        : ifChanged(Number(regretScore.value), props.item.episode.regret_score),
      chosen_option: ifChanged(resolvedChoice() || null, props.item.episode.chosen_option),
      correction_note: textOrClear(correctionNote.value.trim(), props.item.episode.correction_note)
    })
    return () => {
      const episode = props.item.episode
      const latestCard = props.item.reflection_cards?.[0]
      const trace = latestCard?.evidence_packet || {}
      const selectedSources = trace.selected_sources || []
      const excludedTotal = (trace.excluded_private_count || 0)
        + (trace.excluded_rejected_count || 0)
        + (trace.excluded_no_train_count || 0)
      const feedbackEvents = props.item.feedback_events || []
      const outcomeField = (label, node) =>
        h('label', { class: 'outcome-field' }, [h('span', label), node])

      return h('article', {
        class: [
          'decision-card',
          decisionState(props.item),
          props.highlighted ? 'highlighted' : ''
        ]
      }, [
        h('div', { class: 'card-topline' }, [
          h('span', episode.review_date || 'No follow-up'),
          h('span', `${props.item.reflection_cards?.length || 0} cards`),
          episode.confidence != null ? h('span', `${Math.round(episode.confidence * 100)}% confidence`) : null,
          h('span', { class: 'topline-chips' }, decisionChips(props.item).map(chip =>
            h('span', { key: chip.id, class: ['chip', chip.cls] }, chip.label)
          ))
        ]),
        h('h3', episode.decision),
        episode.options?.length
          ? h('div', { class: 'tag-row' }, episode.options.map(option => h('span', option)))
          : null,
        h('div', { class: 'primitive-grid' }, primitiveFields.map(field =>
          episode.primitive_assessment?.[field.key]
            ? h('span', [h('strong', field.label), ` ${episode.primitive_assessment[field.key]}`])
            : null
        )),
        props.item.reflection_cards?.[0]
          ? h('details', { class: 'reflection-details' }, [
              h('summary', 'Latest Reflection Card'),
              h('pre', props.item.reflection_cards[0].content)
            ])
          : null,
        latestCard
          ? h('details', { class: 'context-trace-details', open: props.traceOpen }, [
              h('summary', 'Context Trace'),
              h('div', { class: 'trace-metrics' }, [
                h('span', [h('strong', 'Sources'), ` ${selectedSources.length}`]),
                h('span', [h('strong', 'Excluded'), ` ${excludedTotal}`])
              ]),
              h('section', { class: 'trace-section' }, [
                h('h4', 'Selected Context'),
                selectedSources.length
                  ? h('ul', { class: 'trace-source-list' }, selectedSources.map(source =>
                      h('li', { key: `${source.source_type}-${source.id}` }, [
                        h('span', sourceTypeLabel(source.source_type)),
                        h('strong', source.label || source.id),
                        h('small', source.reason || 'Selected for this decision')
                      ])
                    ))
                  : h('p', { class: 'muted' }, 'No selected context recorded for this card.')
              ]),
              h('section', { class: 'trace-section' }, [
                h('h4', 'Feedback Afterward'),
                feedbackEvents.length
                  ? h('ul', { class: 'trace-feedback-list' }, feedbackEvents.map(event =>
                      h('li', { key: event.id }, [
                        h('span', feedbackEventLabel(event)),
                        h('small', feedbackEventNote(event))
                      ])
                    ))
                  : h('p', { class: 'muted' }, 'No correction or one-click feedback recorded yet.')
              ])
            ])
          : null,
        props.item.prediction_sealed
          ? h('div', { class: 'prediction-sealed-badge' },
              'Twin sealed a prediction — record your choice to reveal it')
          : null,
        episode.twin_prediction
          ? h('div', { class: 'prediction-reveal' }, [
              h('div', { class: 'prediction-headline' }, [
                h('strong', 'Twin predicted: '),
                h('span', episode.twin_prediction.predicted_option),
                episode.twin_prediction.confidence != null
                  ? h('span', { class: 'prediction-confidence' },
                      ` (${Math.round(episode.twin_prediction.confidence * 100)}% confident)`)
                  : null,
                episode.agreement === true
                  ? h('span', { class: 'agreement-badge match' }, 'Matched my choice')
                  : null,
                episode.agreement === false
                  ? h('span', { class: 'agreement-badge miss' }, 'Missed')
                  : null
              ]),
              episode.twin_prediction.rationale
                ? h('p', { class: 'prediction-rationale' }, episode.twin_prediction.rationale)
                : null
            ])
          : null,
        h('details', { class: 'outcome-details', open: !episode.outcome }, [
          h('summary', episode.outcome ? 'Outcome recorded — edit' : 'Record outcome'),
          h('div', { class: 'outcome-row' }, [
            episodeOptions.length
              ? outcomeField('Chosen option', h('select', {
                  class: 'chosen-option-select',
                  value: chosenSelect.value,
                  onChange: event => { chosenSelect.value = event.target.value }
                }, [
                  h('option', { value: '' }, 'Chosen option…'),
                  ...episodeOptions.map(option => h('option', { value: option }, option)),
                  h('option', { value: '__other__' }, 'Other…')
                ]))
              : null,
            (!episodeOptions.length || chosenSelect.value === '__other__')
              ? outcomeField(episodeOptions.length ? 'Other choice' : 'Chosen option', h('input', {
                  value: chosenOther.value,
                  placeholder: 'Chosen option',
                  onInput: event => { chosenOther.value = event.target.value }
                }))
              : null,
            outcomeField('Why?', h('input', {
              class: 'choice-reason',
              value: choiceReason.value,
              placeholder: 'Why you chose it, in your own words',
              onInput: event => { choiceReason.value = event.target.value }
            })),
            outcomeField('Outcome', h('input', {
              value: outcome.value,
              placeholder: 'What actually happened',
              onInput: event => { outcome.value = event.target.value }
            })),
            outcomeField('Lesson', h('input', {
              value: lesson.value,
              placeholder: 'What it taught you',
              onInput: event => { lesson.value = event.target.value }
            })),
            outcomeField('Regret (0-10)', h('input', {
              value: regretScore.value,
              type: 'number',
              min: '0',
              max: '10',
              placeholder: '0',
              onInput: event => { regretScore.value = event.target.value }
            })),
            h('button', { class: 'btn btn-primary btn-sm save-outcome', onClick: save }, 'Save Outcome')
          ]),
          episode.agreement === false
            ? h('div', { class: 'correction-row' }, [
                outcomeField('Why was the twin wrong?', h('input', {
                  value: correctionNote.value,
                  placeholder: 'Why was the twin wrong?',
                  onInput: event => { correctionNote.value = event.target.value }
                }))
              ])
            : null
        ])
      ])
    }
  }
})
</script>
