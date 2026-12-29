import { useLayoutEffect, useMemo, useRef, useState } from 'react'
import { cleanHtml, needsFrame } from '../lib/outputHtml'

/** HTML from a cell's output, shown without letting it act as the app. */
export default function HtmlOutput({ html, className = '' }: { html: string; className?: string }) {
  const framed = needsFrame(html)
  const clean = useMemo(() => (framed ? '' : cleanHtml(html)), [framed, html])
  if (framed) return <HtmlFrame html={html} />
  // `contain` keeps positioned elements from covering the rest of the app.
  return (
    <div
      className={`viz-container ${className}`}
      style={{ contain: 'paint' }}
      dangerouslySetInnerHTML={{ __html: clean }}
    />
  )
}

/** Runs HTML and its scripts in a frame with an origin of its own, which can
 * read nothing of PrismNote and is refused by its server. `fill` takes the
 * parent's height instead of the content's. */
export function HtmlFrame({ html, fill = false }: { html: string; fill?: boolean }) {
  // A frame shows one document, so other HTML needs a new one.
  return <Frame key={html} html={html} fill={fill} />
}

function Frame({ html, fill }: { html: string; fill: boolean }) {
  const frame = useRef<HTMLIFrameElement>(null)
  const [height, setHeight] = useState(360)

  // Before paint, so that the frame cannot be ready before this listens.
  useLayoutEffect(() => {
    const onMessage = (event: MessageEvent) => {
      const target = frame.current?.contentWindow
      if (!target || event.source !== target) return
      // '*' because a sandboxed frame has no origin that could be named.
      if (event.data?.ready === true) target.postMessage({ html }, '*')
      const wanted = event.data?.height
      if (typeof wanted === 'number' && Number.isFinite(wanted)) setHeight(Math.min(Math.max(wanted, 40), 800))
    }
    window.addEventListener('message', onMessage)
    return () => window.removeEventListener('message', onMessage)
  }, [html])

  return (
    <iframe
      ref={frame}
      title="Cell output"
      // Never add allow-same-origin: it would let the HTML act as the app.
      sandbox="allow-scripts"
      src="/output-frame.html"
      className={`w-full border-0 bg-white rounded ${fill ? 'h-full' : ''}`}
      style={fill ? undefined : { height }}
    />
  )
}
