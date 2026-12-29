// Markdown may contain HTML, and the preview component passes all of it on.
// Notebooks and AI answers are untrusted, so keep only what formats text.

interface Node {
  type: string
  tagName?: string
  properties?: Record<string, unknown>
  children?: Node[]
}

const TAGS = new Set(
  (
    'a abbr b blockquote br caption center cite code col colgroup dd del details dfn div dl dt em figcaption figure ' +
    'h1 h2 h3 h4 h5 h6 hr i img input ins kbd li mark ol p picture pre q s samp section small source span strike ' +
    'strong sub summary sup table tbody td tfoot th thead tr tt u ul var ' +
    // Drawn by the preview itself: the copy button, link anchors and alerts.
    'svg path'
  ).split(' '),
)

// Their text is code or fallback content, not something to read.
const DROP_WITH_TEXT = new Set(['script', 'style', 'iframe', 'object', 'noscript', 'template', 'title', 'textarea'])

function cleanChildren(node: Node): void {
  node.children = (node.children ?? []).flatMap((child) => {
    if (child.type !== 'element') return child.type === 'text' ? [child] : []
    const tag = (child.tagName ?? '').toLowerCase()
    if (DROP_WITH_TEXT.has(tag)) return []
    cleanChildren(child)
    if (!TAGS.has(tag)) return child.children ?? []
    for (const name of Object.keys(child.properties ?? {})) {
      if (/^on|^(srcdoc|formaction|action|ping)$/i.test(name)) delete child.properties?.[name]
    }
    // Task lists are the only inputs Markdown has.
    if (tag === 'input') child.properties = { type: 'checkbox', disabled: true, checked: child.properties?.checked }
    return [child]
  })
}

/** Rehype plugin: removes every element that is not on the list above. */
export const safeElements = () => cleanChildren

/** Addresses that open something; not `javascript:` and the like. */
export function safeUrl(url: string): string {
  // Browsers ignore control characters and spaces inside the scheme.
  // eslint-disable-next-line no-control-regex
  const scheme = /^([^/?#:]*):/.exec(url.replace(/[\u0000-\u0020]/g, ''))?.[1].toLowerCase()
  if (scheme === undefined || ['http', 'https', 'mailto'].includes(scheme)) return url
  return /^data:image\/(png|jpe?g|gif|webp|svg\+xml)[;,]/i.test(url) ? url : ''
}
