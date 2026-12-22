<template>
  <BaseModal
    title="Send Feedback"
    max-width="520px"
    @close="$emit('close')"
  >
    <template v-if="!previewData">
      <div
        v-if="heldMessage"
        class="error-message held-message"
      >
        {{ heldMessage }}
      </div>

      <!-- Feedback Type Selection -->
      <div class="type-section">
        <label class="section-label">Type</label>
        <div class="type-options">
          <div
            v-for="type in feedbackTypes"
            :key="type.value"
            class="type-option"
            :class="{ selected: selectedType === type.value }"
            @click="selectedType = type.value"
          >
            <span class="option-icon">{{ type.icon }}</span>
            <div class="option-text">
              <span class="option-label">{{ type.label }}</span>
              <span class="option-desc">{{ type.description }}</span>
            </div>
          </div>
        </div>
      </div>

      <!-- Title Input -->
      <div class="input-section">
        <label class="section-label">Title</label>
        <input
          v-model="title"
          type="text"
          class="text-input"
          placeholder="Brief summary of your feedback..."
          maxlength="200"
          @input="validateForm"
        >
        <span
          class="char-count"
          :class="{ error: title.length < 5 || title.length > 200 }"
        >
          {{ title.length }}/200
        </span>
      </div>

      <!-- Description Input -->
      <div class="input-section">
        <label class="section-label">Description</label>
        <textarea
          v-model="description"
          class="textarea-input"
          placeholder="Please provide details about your feedback, bug, or feature request..."
          maxlength="10000"
          rows="6"
          @input="validateForm"
        />
        <span
          class="char-count"
          :class="{ error: description.length < 10 || description.length > 10000 }"
        >
          {{ description.length }}/10000
        </span>
      </div>

      <!-- Attachments: on by default, reviewed in the next step -->
      <div class="system-info-section">
        <label class="checkbox-label">
          <input
            v-model="includeSystemInfo"
            type="checkbox"
            data-testid="feedback-include-system"
          >
          Attach app version and OS
        </label>
        <label class="checkbox-label">
          <input
            v-model="includeLogs"
            type="checkbox"
            data-testid="feedback-include-logs"
          >
          Attach recent app logs (paths, names and keys removed)
        </label>
        <p class="public-note">
          Reports become public GitHub issues. You'll see exactly what is sent before it goes.
        </p>
      </div>
    </template>

    <!-- Step 2: exact preview of the public issue -->
    <div
      v-else
      class="preview-section"
      data-testid="feedback-preview"
    >
      <p class="public-note">
        This is exactly what will be posted publicly on GitHub. Check that it contains nothing private,
        or go back and untick the attachments.
      </p>
      <div class="preview-title">
        {{ previewData.title }}
      </div>
      <pre class="preview-body">{{ previewData.body }}</pre>
    </div>

    <!-- Error Message -->
    <div
      v-if="errorMessage"
      class="error-message"
    >
      {{ errorMessage }}
    </div>

    <!-- Success Message -->
    <div
      v-if="successMessage"
      class="success-message"
    >
      {{ successMessage }}
      <a
        v-if="issueUrl"
        :href="issueUrl"
        target="_blank"
        class="issue-link"
      >
        View Issue →
      </a>
    </div>

    <template #footer>
      <button
        class="btn btn-ghost"
        :disabled="isSubmitting"
        @click="$emit('close')"
      >
        {{ submitted ? 'Close' : 'Cancel' }}
      </button>
      <button
        v-if="previewData && !submitted"
        class="btn btn-ghost"
        :disabled="isSubmitting"
        data-testid="feedback-back"
        @click="previewData = null"
      >
        Back to edit
      </button>
      <button
        v-if="!submitted && !previewData"
        class="btn btn-primary"
        :disabled="!isValid || isPreviewing"
        data-testid="feedback-review"
        @click="handlePreview"
      >
        <span
          v-if="isPreviewing"
          class="loading-spinner"
        />
        {{ isPreviewing ? 'Preparing...' : 'Review report' }}
      </button>
      <button
        v-if="!submitted && previewData"
        class="btn btn-primary"
        :disabled="isSubmitting"
        data-testid="feedback-send"
        @click="handleSubmit"
      >
        <span
          v-if="isSubmitting"
          class="loading-spinner"
        />
        {{ isSubmitting ? 'Sending...' : 'Send report' }}
      </button>
    </template>
  </BaseModal>
</template>

<script setup>
import { ref, computed, onMounted } from 'vue'
import BaseModal from '@/components/BaseModal.vue'
import { feedback as feedbackApi } from '../api/client'

const emit = defineEmits(['close', 'submitted'])

const selectedType = ref('bug')
const title = ref('')
const description = ref('')
// Version, OS and redacted logs are attached by default so a fixer can
// reproduce; the user reviews the exact text before anything is sent.
const includeSystemInfo = ref(true)
const includeLogs = ref(true)
const previewData = ref(null)
const isPreviewing = ref(false)
const isSubmitting = ref(false)
const errorMessage = ref('')
const heldMessage = ref('')
const successMessage = ref('')
const issueUrl = ref('')
const submitted = ref(false)

const feedbackTypes = [
  { value: 'bug', icon: '🐛', label: 'Bug Report', description: 'Something isn\'t working correctly' },
  { value: 'feature', icon: '💡', label: 'Feature Request', description: 'Suggest a new feature or improvement' },
  { value: 'general', icon: '💬', label: 'General Feedback', description: 'Share your thoughts or questions' },
]

const isValid = computed(() => {
  const titleLen = title.value.trim().length
  const descLen = description.value.trim().length
  return titleLen >= 5 && titleLen <= 200 && descLen >= 10 && descLen <= 10000
})

function validateForm() {
  errorMessage.value = ''
}

async function buildFeedbackData() {
  let systemInfo = null
  if (includeSystemInfo.value) {
    try {
      systemInfo = await feedbackApi.getSystemInfo(window.location.pathname)
    } catch (e) {
      console.warn('Failed to load system info:', e)
    }
  }
  return {
    title: title.value.trim(),
    description: description.value.trim(),
    feedback_type: selectedType.value,
    include_system_info: includeSystemInfo.value,
    system_info: systemInfo,
    include_logs: includeLogs.value,
    logs: null,
  }
}

async function handlePreview() {
  if (!isValid.value || isPreviewing.value) return
  isPreviewing.value = true
  errorMessage.value = ''
  try {
    const data = await buildFeedbackData()
    const preview = await feedbackApi.preview(data)
    // Send exactly the previewed logs, not a fresh capture.
    previewData.value = { ...preview, request: { ...data, logs: preview.logs ?? null } }
  } catch (e) {
    console.error('Failed to prepare feedback preview:', e)
    errorMessage.value = (e && e.message) || String(e) || 'Could not prepare the report'
  } finally {
    isPreviewing.value = false
  }
}

async function handleSubmit() {
  if (!previewData.value || isSubmitting.value) return

  isSubmitting.value = true
  errorMessage.value = ''
  successMessage.value = ''

  try {
    const response = await feedbackApi.submit(previewData.value.request)

    if (response.success) {
      submitted.value = true
      if (response.queued) {
        successMessage.value = 'Feedback saved. It will be sent the next time Grafyn starts.'
      } else {
        successMessage.value = response.message
        issueUrl.value = response.issue_url || ''
      }
      emit('submitted', response)
    } else {
      errorMessage.value = response.message || 'Failed to submit feedback'
    }
  } catch (e) {
    console.error('Failed to submit feedback:', e)
    errorMessage.value = (e && e.message) || String(e) || 'An unexpected error occurred'
  } finally {
    isSubmitting.value = false
  }
}

onMounted(async () => {
  // Check if service is configured
  try {
    const status = await feedbackApi.status()
    if (!status.configured) {
      errorMessage.value = 'Feedback service is not configured. Please contact the administrator.'
    }
    if (status.held_count > 0) heldMessage.value = status.message
  } catch (e) {
    console.warn('Could not check feedback status:', e)
  }
})
</script>

<style scoped>
/* Animation overrides — BaseModal provides the overlay/modal structure */
:deep(.base-modal-overlay) {
  animation: fadeIn 0.2s ease;
}

:deep(.base-modal) {
  animation: slideUp 0.3s ease;
}

@keyframes fadeIn {
  from { opacity: 0; }
  to { opacity: 1; }
}

@keyframes slideUp {
  from { transform: translateY(20px); opacity: 0; }
  to { transform: translateY(0); opacity: 1; }
}

.section-label {
  display: block;
  font-size: 0.8rem;
  font-weight: 600;
  color: var(--text-muted);
  text-transform: uppercase;
  letter-spacing: 0.05em;
  margin-bottom: var(--spacing-sm);
}

.type-section {
  margin-bottom: var(--spacing-lg);
}

.type-options {
  display: flex;
  gap: var(--spacing-sm);
}

.type-option {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--spacing-xs);
  padding: var(--spacing-md);
  border: 1px solid var(--bg-tertiary);
  border-radius: var(--radius-md);
  cursor: pointer;
  transition: all var(--transition-fast);
  text-align: center;
}

.type-option:hover {
  background: var(--bg-hover);
  border-color: var(--text-muted);
}

.type-option.selected {
  background: var(--accent-primary);
  background: linear-gradient(135deg, var(--accent-primary) 0%, var(--accent-secondary) 100%);
  border-color: var(--accent-primary);
}

.type-option.selected .option-label,
.type-option.selected .option-desc {
  color: white;
}

.option-icon {
  font-size: 1.5rem;
}

.option-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.option-label {
  font-weight: 600;
  font-size: 0.9rem;
  color: var(--text-primary);
}

.option-desc {
  font-size: 0.75rem;
  color: var(--text-muted);
}

.input-section {
  margin-bottom: var(--spacing-md);
  position: relative;
}

.text-input,
.textarea-input {
  width: 100%;
  padding: var(--spacing-sm) var(--spacing-md);
  background: var(--bg-primary);
  border: 1px solid var(--bg-tertiary);
  border-radius: var(--radius-md);
  color: var(--text-primary);
  font-size: 0.95rem;
  font-family: inherit;
  transition: all var(--transition-fast);
  box-sizing: border-box;
}

.textarea-input {
  resize: vertical;
  min-height: 120px;
}

.text-input:focus,
.textarea-input:focus {
  outline: none;
  border-color: var(--accent-primary);
  box-shadow: 0 0 0 3px rgba(var(--accent-primary-rgb), 0.15);
}

.char-count {
  position: absolute;
  right: 8px;
  bottom: -18px;
  font-size: 0.75rem;
  color: var(--text-muted);
}

.char-count.error {
  color: var(--error);
}

.system-info-section {
  margin-top: var(--spacing-lg);
  margin-bottom: var(--spacing-md);
}

.checkbox-label {
  display: flex;
  align-items: center;
  gap: var(--spacing-sm);
  font-size: 0.9rem;
  color: var(--text-secondary);
  cursor: pointer;
}

.checkbox-label input {
  accent-color: var(--accent-primary);
}

.checkbox-label + .checkbox-label {
  margin-top: var(--spacing-xs);
}

.public-note {
  margin: 8px 0 0;
  font-size: 12px;
  color: var(--text-muted);
}

.preview-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.preview-title {
  font-weight: 600;
}

.preview-body {
  max-height: 320px;
  overflow: auto;
  margin: 0;
  padding: 10px;
  font-size: 12px;
  white-space: pre-wrap;
  word-break: break-word;
  border-radius: 6px;
  background: var(--bg-secondary, rgba(127, 127, 127, 0.08));
  border: 1px solid var(--border-color, rgba(127, 127, 127, 0.25));
}

.error-message {
  margin-top: var(--spacing-md);
  padding: var(--spacing-sm) var(--spacing-md);
  background: rgba(239, 68, 68, 0.1);
  border: 1px solid rgba(239, 68, 68, 0.3);
  border-radius: var(--radius-md);
  color: #ef4444;
  font-size: 0.9rem;
}

.held-message {
  margin: 0 0 var(--spacing-md);
}

.success-message {
  margin-top: var(--spacing-md);
  padding: var(--spacing-sm) var(--spacing-md);
  background: rgba(34, 197, 94, 0.1);
  border: 1px solid rgba(34, 197, 94, 0.3);
  border-radius: var(--radius-md);
  color: #22c55e;
  font-size: 0.9rem;
}

.issue-link {
  display: inline-block;
  margin-top: var(--spacing-xs);
  color: var(--accent-primary);
  text-decoration: none;
}

.issue-link:hover {
  text-decoration: underline;
}

.btn {
  padding: var(--spacing-sm) var(--spacing-lg);
  border-radius: var(--radius-md);
  font-weight: 500;
  cursor: pointer;
  transition: all var(--transition-fast);
  display: flex;
  align-items: center;
  gap: var(--spacing-sm);
}

.btn-ghost {
  background: transparent;
  border: 1px solid var(--bg-tertiary);
  color: var(--text-secondary);
}

.btn-ghost:hover:not(:disabled) {
  background: var(--bg-hover);
  color: var(--text-primary);
}

.btn-primary {
  background: linear-gradient(135deg, var(--accent-primary) 0%, var(--accent-secondary) 100%);
  border: none;
  color: white;
}

.btn-primary:hover:not(:disabled) {
  transform: translateY(-1px);
  box-shadow: 0 4px 12px rgba(var(--accent-primary-rgb), 0.3);
}

.btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.loading-spinner {
  width: 16px;
  height: 16px;
  border: 2px solid rgba(255, 255, 255, 0.3);
  border-top-color: white;
  border-radius: 50%;
  animation: spin 0.8s linear infinite;
}

@keyframes spin {
  to { transform: rotate(360deg); }
}

/* Responsive adjustments */
@media (max-width: 480px) {
  .type-options {
    flex-direction: column;
  }

  .type-option {
    flex-direction: row;
    justify-content: flex-start;
    text-align: left;
  }

  .option-icon {
    font-size: 1.25rem;
  }
}
</style>
