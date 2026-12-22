import { describe, expect, it } from 'vitest'
import { mount } from '@vue/test-utils'
import TreeNav from '@/components/TreeNav.vue'

// Same fields as NoteMeta in models/note.rs
const meta = (id, title, tags = []) => ({
  id,
  title,
  tags,
  status: 'draft',
  aliases: [],
  relative_path: `${id}.md`
})

const section = (wrapper, label) =>
  wrapper.findAll('.nav-section').find(s => s.find('.label').text() === label)

describe('TreeNav', () => {
  it('lists every note once, sorted into its section by title and tag', () => {
    const wrapper = mount(TreeNav, {
      props: {
        notes: [
          meta('c1', 'Canvas: Pricing talk'),
          meta('a1', 'Atomic: Pricing floor'),
          meta('a2', 'Atomic: Unrelated', ['work']),
          meta('h1', 'Hub: Work', ['work']),
          meta('n1', 'Plain note')
        ]
      }
    })

    // Old vaults: an atomic that shares a word with a canvas note sits below it
    expect(section(wrapper, 'Canvas Exports').find('.nested').text()).toContain('Pricing floor')
    expect(section(wrapper, 'Atomic Notes').findAll('.nav-item').map(i => i.find('.file-name').text())).toEqual(['Unrelated'])
    expect(section(wrapper, 'Work').text()).toContain('🗺️')
    expect(section(wrapper, 'Uncategorized').text()).toContain('Plain note')
    expect(wrapper.findAll('.nav-item')).toHaveLength(5)
  })

  it('lists notes tagged with the name of a built-in object member', () => {
    const wrapper = mount(TreeNav, {
      props: { notes: [meta('n1', 'Class notes', ['constructor']), meta('n2', 'Other', ['x'])] }
    })

    expect(wrapper.findAll('.nav-item').map(i => i.find('.file-name').text())).toEqual(['Class notes', 'Other'])
  })
})
