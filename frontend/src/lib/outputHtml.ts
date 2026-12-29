// HTML from a notebook is untrusted: the file may come from anyone, and its
// saved outputs are shown as soon as it is opened.

import DOMPurify from 'dompurify'

// pandas puts this one, harmless without its table, in front of every table.
const SCOPED_STYLE = /<style scoped>[\s\S]*?<\/style>/gi

/** Whether the HTML only works with its own scripts or styles, as charts do.
 * This picks how it looks best; both ways of showing it are safe. */
export function needsFrame(html: string): boolean {
  return /<(script|style|link|iframe)\b/i.test(html.replace(SCOPED_STYLE, ''))
}

/** HTML that can go into the page: no scripts, page-wide styles or forms. */
export function cleanHtml(html: string): string {
  return DOMPurify.sanitize(html, {
    FORBID_TAGS: ['style', 'form', 'input', 'button', 'select', 'textarea'],
  })
}
