import MDPreview from '@uiw/react-markdown-preview'
import type { CSSProperties } from 'react'
import { safeElements, safeUrl } from '../lib/safeMarkdown'

const PLUGINS = [safeElements]

/** Formatted Markdown. Use this, not the preview component itself, which
 * would let HTML in the text run scripts. */
export default function Markdown({ source, style }: { source: string; style?: CSSProperties }) {
  return (
    <MDPreview
      source={source}
      rehypePlugins={PLUGINS}
      urlTransform={safeUrl}
      // `contain` keeps positioned elements from covering the rest of the app.
      style={{ contain: 'paint', ...style }}
    />
  )
}
