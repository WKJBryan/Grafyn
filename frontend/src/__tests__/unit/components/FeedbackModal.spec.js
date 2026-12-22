import { describe, it, expect, vi, beforeEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import FeedbackModal from '@/components/FeedbackModal.vue'

const { submit, preview, status, getSystemInfo } = vi.hoisted(() => ({
  submit: vi.fn(),
  preview: vi.fn(),
  status: vi.fn(),
  getSystemInfo: vi.fn(),
}))

vi.mock('@/api/client', () => ({
  feedback: { submit, preview, status, getSystemInfo },
  isDesktopApp: () => true,
}))

const SYSTEM = { platform: 'linux x86_64', app_version: '0.5.0', runtime: 'tauri-desktop' }

async function fillAndReview(wrapper) {
  await wrapper.find('input.text-input').setValue('Canvas crashes on send')
  await wrapper.find('textarea').setValue('Clicking send closes the whole app.')
  await wrapper.find('[data-testid="feedback-review"]').trigger('click')
  await flushPromises()
}

describe('FeedbackModal', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    status.mockResolvedValue({ configured: true, pending_count: 0, message: 'ok' })
    getSystemInfo.mockResolvedValue(SYSTEM)
    preview.mockResolvedValue({
      title: 'Canvas crashes on send',
      body: '## Bug Report\n\nClicking send closes the whole app.\n\n<details>LOGS</details>',
      labels: ['bug', 'user-feedback'],
      logs: 'ERROR grafyn: boom at <vault>/<note>.md',
    })
    submit.mockResolvedValue({ success: true, queued: false, message: 'Submitted as #7', issue_url: 'https://github.com/x/y/issues/7' })
  })

  it('attaches system info and logs by default and shows the exact public preview', async () => {
    const wrapper = mount(FeedbackModal)
    await flushPromises()

    expect(wrapper.find('[data-testid="feedback-include-system"]').element.checked).toBe(true)
    expect(wrapper.find('[data-testid="feedback-include-logs"]').element.checked).toBe(true)
    expect(wrapper.find('[data-testid="feedback-send"]').exists()).toBe(false)

    await fillAndReview(wrapper)

    expect(preview).toHaveBeenCalledWith(expect.objectContaining({
      feedback_type: 'bug',
      include_system_info: true,
      system_info: SYSTEM,
      include_logs: true,
    }))
    expect(wrapper.find('[data-testid="feedback-preview"]').text()).toContain('<details>LOGS</details>')
    expect(submit).not.toHaveBeenCalled()
  })

  it('names a held report and still lets the user send another one', async () => {
    const message = '1 report could not be confirmed; check GitHub before sending it again'
    status.mockResolvedValue({ configured: true, pending_count: 0, held_count: 1, message })
    const wrapper = mount(FeedbackModal)
    await flushPromises()
    await wrapper.find('input.text-input').setValue('Canvas crashes on send')

    expect(wrapper.text()).toContain(message)

    await fillAndReview(wrapper)
    expect(wrapper.find('[data-testid="feedback-send"]').exists()).toBe(true)
  })

  it('shows no service status when nothing is held', async () => {
    status.mockResolvedValue({ configured: true, pending_count: 0, held_count: 0, message: 'Feedback service ready' })
    const wrapper = mount(FeedbackModal)
    await flushPromises()

    expect(wrapper.text()).not.toContain('Feedback service ready')
  })

  it('sends the previewed logs rather than a fresh capture', async () => {
    const wrapper = mount(FeedbackModal)
    await flushPromises()
    await fillAndReview(wrapper)

    await wrapper.find('[data-testid="feedback-send"]').trigger('click')
    await flushPromises()

    expect(submit).toHaveBeenCalledWith(expect.objectContaining({
      include_logs: true,
      logs: 'ERROR grafyn: boom at <vault>/<note>.md',
    }))
    expect(wrapper.text()).toContain('Submitted as #7')
  })

  it('omits attachments when the user unticks them', async () => {
    preview.mockResolvedValue({ title: 't', body: 'plain', labels: [], logs: null })
    const wrapper = mount(FeedbackModal)
    await flushPromises()
    await wrapper.find('[data-testid="feedback-include-system"]').setValue(false)
    await wrapper.find('[data-testid="feedback-include-logs"]').setValue(false)
    await fillAndReview(wrapper)

    expect(getSystemInfo).not.toHaveBeenCalled()
    expect(preview).toHaveBeenCalledWith(expect.objectContaining({
      include_system_info: false,
      system_info: null,
      include_logs: false,
    }))
  })

  it('goes back to the form to edit', async () => {
    const wrapper = mount(FeedbackModal)
    await flushPromises()
    await fillAndReview(wrapper)
    await wrapper.find('[data-testid="feedback-back"]').trigger('click')
    expect(wrapper.find('textarea').element.value).toBe('Clicking send closes the whole app.')
  })

  it('shows a refusal such as a rate limit', async () => {
    submit.mockResolvedValue({ success: false, queued: false, message: 'Too many reports from this device today.' })
    const wrapper = mount(FeedbackModal)
    await flushPromises()
    await fillAndReview(wrapper)
    await wrapper.find('[data-testid="feedback-send"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('.error-message').text()).toContain('Too many reports')
  })
})
