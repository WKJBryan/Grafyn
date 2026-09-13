import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import WorkingNoteWorkspace from '@/components/canvas/WorkingNoteWorkspace.vue'
import NoteEditorFrame from '@/components/NoteEditorFrame.vue'
import NoteEditor from '@/components/NoteEditor.vue'

const api = vi.hoisted(() => ({ getWorkingNote: vi.fn(), saveWorkingNote: vi.fn(), exportToNote: vi.fn() }))
vi.mock('@/api/client', () => ({ canvas: api, notes: {}, zettelkasten: {} }))
vi.mock('@/composables/useToast', () => ({ useToast: () => ({ warning: vi.fn(), error: vi.fn() }) }))
const note = { id: 'working-1', title: 'Working note', content: 'My synthesis\n\n<!-- transcript -->', tags: [], status: 'draft' }
const metadata = { note, note_id: note.id, vault_key: 'vault-A', revision: 'rev-1', missing: false }
const mountWorkspace = () => mount(WorkingNoteWorkspace, { props: { sessionId: 'session-1' }, global: { stubs: { Teleport: true, LinkCandidateModal: true } } })
const button = (wrapper, label) => wrapper.findAll('button').find(item => item.text() === label)
beforeEach(() => {
  vi.clearAllMocks()
  api.getWorkingNote.mockResolvedValue(structuredClone(metadata))
  api.saveWorkingNote.mockResolvedValue({ revision: 'rev-2', note_id: note.id, vault_key: 'vault-A' })
  api.exportToNote.mockResolvedValue({ revision: 'rev-2', note_id: note.id, vault_key: 'vault-A' })
})

describe('Working note workspace', () => {
  it('saves content against the captured revision and vault', async () => {
    const wrapper = mountWorkspace()
    await flushPromises()
    await wrapper.find('textarea').setValue('New authored synthesis')
    expect(wrapper.text()).toContain('Unsaved changes')
    await button(wrapper, 'Save').trigger('click')
    await flushPromises()
    expect(api.saveWorkingNote).toHaveBeenCalledWith('session-1', { content: 'New authored synthesis', expectedRevision: 'rev-1', expectedVault: 'vault-A' })
    expect(wrapper.text()).not.toContain('Unsaved changes')
    expect(wrapper.find('.title-input').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Delete')
    wrapper.unmount()
  })

  it('keeps a dirty draft after a revision conflict and supports Stay or Discard', async () => {
    api.saveWorkingNote.mockRejectedValue('working_note_revision_conflict: changed elsewhere')
    const wrapper = mountWorkspace()
    await flushPromises()
    await wrapper.find('textarea').setValue('Do not lose this')
    expect(await wrapper.vm.save()).toBe(false)
    await flushPromises()
    expect(wrapper.find('[role="alert"]').text()).toContain('This note changed elsewhere')
    expect(wrapper.find('textarea').element.value).toBe('Do not lose this')
    const stay = wrapper.vm.guardLeave()
    await flushPromises()
    await button(wrapper, 'Stay').trigger('click')
    expect(await stay).toBe(false)
    const discard = wrapper.vm.guardLeave()
    await flushPromises()
    await button(wrapper, 'Discard changes').trigger('click')
    expect(await discard).toBe(true)
    expect(wrapper.find('textarea').element.value).toBe(note.content)
    wrapper.unmount()
  })

  it('inserts selected text after existing authored content without autosaving', async () => {
    const wrapper = mountWorkspace()
    await flushPromises()
    await wrapper.vm.insertText('### Selected response\nEvidence A')
    expect(wrapper.find('textarea').element.value).toBe(`${note.content}\n\n### Selected response\nEvidence A\n`)
    expect(api.saveWorkingNote).not.toHaveBeenCalled()
    expect(wrapper.vm.dirty).toBe(true)
    wrapper.unmount()
  })

  it('keeps text typed during a save dirty and prevents leaving until it is saved', async () => {
    let resolveSave
    api.saveWorkingNote.mockImplementationOnce(() => new Promise(resolve => { resolveSave = resolve }))
    const wrapper = mountWorkspace()
    await flushPromises()
    await wrapper.find('textarea').setValue('First revision')
    const pending = wrapper.vm.save()
    await wrapper.find('textarea').setValue('More thought while saving')
    resolveSave({ revision: 'rev-2', note_id: note.id, vault_key: 'vault-A' })
    expect(await pending).toBe(false)
    expect(wrapper.find('textarea').element.value).toBe('More thought while saving')
    expect(wrapper.vm.dirty).toBe(true)
    expect(await wrapper.vm.save()).toBe(true)
    expect(api.saveWorkingNote.mock.calls[1][1]).toMatchObject({ content: 'More thought while saving', expectedRevision: 'rev-2' })
    wrapper.unmount()
  })

  it('reuses the copy request id when retrying an uncertain failure', async () => {
    api.exportToNote.mockRejectedValueOnce('write interrupted')
    const wrapper = mountWorkspace()
    await flushPromises()
    await button(wrapper, 'Save a copy').trigger('click')
    await flushPromises()
    await button(wrapper, 'Save a copy').trigger('click')
    await flushPromises()
    const first = api.exportToNote.mock.calls[0][1]
    expect(first).toMatchObject({ mode: 'save_copy', expected_revision: 'rev-1', expected_vault: 'vault-A' })
    expect(api.exportToNote.mock.calls[1][1].request_id).toBe(first.request_id)
    wrapper.unmount()
  })

  it('discards a stale note lookup when the selected session changes', async () => {
    let resolveOld
    api.getWorkingNote.mockImplementation(id => id === 'session-1' ? new Promise(resolve => { resolveOld = resolve }) : Promise.resolve({ ...metadata, note: { ...note, id: 'second', content: 'Second session' } }))
    const wrapper = mountWorkspace()
    await wrapper.setProps({ sessionId: 'session-2' })
    await flushPromises()
    resolveOld(metadata)
    await flushPromises()
    expect(wrapper.find('textarea').element.value).toBe('Second session')
    wrapper.unmount()
  })
})

describe('Notes reading frame', () => {
  it('keeps the same dirty editor when expanding and docking', async () => {
    const wrapper = mount(NoteEditorFrame, { props: { title: note.title }, slots: { default: { components: { NoteEditor }, data: () => ({ note }), template: '<NoteEditor :note="note" />' } } })
    await wrapper.find('textarea').setValue('Draft kept across presentation')
    const editorElement = wrapper.find('textarea').element
    await button(wrapper, 'Expand').trigger('click')
    expect(wrapper.classes()).toContain('editor-expanded')
    expect(wrapper.find('textarea').element).toBe(editorElement)
    await button(wrapper, 'Dock').trigger('click')
    expect(wrapper.find('textarea').element.value).toBe('Draft kept across presentation')
    wrapper.unmount()
  })
})
