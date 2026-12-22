import { describe, expect, it } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import TagTree from '@/components/TagTree.vue'
import TagTreeNode from '@/components/TagTreeNode.vue'

describe('TagTree', () => {
  it('lists and counts tags named after built-in object members', async () => {
    const wrapper = mount(TagTree, { props: { tags: ['constructor', 'constructor', 'work/toString'] } })
    await flushPromises()

    const nodes = wrapper.findAllComponents(TagTreeNode)
    expect(nodes.map(node => node.props('name'))).toEqual(['constructor', 'work'])
    expect(nodes[0].find('.tag-count').text()).toBe('2')
    expect(Object.keys(nodes[1].props('children'))).toEqual(['toString'])
  })
})
