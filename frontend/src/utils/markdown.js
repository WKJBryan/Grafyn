import DOMPurify from 'dompurify'
import { marked } from 'marked'

marked.use({
  breaks: true,
  gfm: true,
  renderer: {
    // Targets for [text](#heading) links inside a note
    heading(text, level, plainText) {
      const id = plainText.toLowerCase().replace(/[^\w]+/g, '-')
      return `<h${level} id="${id}">${text}</h${level}>\n`
    }
  }
})

/**
 * Render markdown to sanitized HTML.
 * All user-controlled markdown MUST go through this function before v-html binding.
 */
export function renderMarkdown(content) {
  if (!content) return ''
  return DOMPurify.sanitize(marked(content))
}
