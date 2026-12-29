import { describe, expect, it } from 'vitest'
import { needsFrame } from '../lib/outputHtml'
import { safeElements, safeUrl } from '../lib/safeMarkdown'

describe('needsFrame', () => {
  it('frames HTML that brings scripts or styles', () => {
    for (const html of ['<div></div><script>1</script>', '<STYLE>a{}</STYLE>', '<link rel=stylesheet>']) {
      expect(needsFrame(html)).toBe(true)
    }
  })
  it('keeps tables, including those of pandas, in the page', () => {
    expect(needsFrame('<table><tr><td>1</td></tr></table>')).toBe(false)
    expect(needsFrame('<div>\n<style scoped>\n td {}\n</style>\n<table></table></div>')).toBe(false)
  })
})

describe('safeUrl', () => {
  it('drops addresses that run code', () => {
    for (const url of ['javascript:alert(1)', ' JaVa\nScript:alert(1)', 'vbscript:x', 'data:text/html,<script>']) {
      expect(safeUrl(url)).toBe('')
    }
  })
  it('keeps ordinary ones', () => {
    for (const url of ['https://a.b/c:d', '/x', '#y', 'a/b:c', 'mailto:a@b.c', 'data:image/png;base64,AA']) {
      expect(safeUrl(url)).toBe(url)
    }
  })
})

describe('safeElements', () => {
  const el = (tagName: string, properties = {}, children: object[] = []) => ({ type: 'element', tagName, properties, children })
  it('removes active elements and handlers, and keeps the text of unknown ones', () => {
    const text = { type: 'text', value: 'hi' }
    const root = {
      type: 'root',
      children: [
        el('iframe', { srcDoc: '<script>1</script>' }),
        el('p', { onClick: 'x()', id: 'a' }, [el('form', { action: '/api' }, [text]), el('script', {}, [text])]),
        el('input', { type: 'text', checked: true }),
      ],
    }
    safeElements()(root)
    expect(root.children).toEqual([
      el('p', { id: 'a' }, [text]),
      el('input', { type: 'checkbox', disabled: true, checked: true }),
    ])
  })
})
