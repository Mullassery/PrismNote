import { defineConfig, type Plugin } from 'vite'
import react from '@vitejs/plugin-react'
import { visualizer } from 'rollup-plugin-visualizer'

// Monaco carries its own, older copy of the DOMPurify HTML sanitizer, which
// npm's overrides cannot reach. Builds use the patched npm package instead.
// The build fails if Monaco moves its copy, so this cannot stop working unseen.
function patchedMonacoSanitizer(): Plugin {
  let replaced = false
  return {
    name: 'patched-monaco-sanitizer',
    apply: 'build',
    enforce: 'pre',
    resolveId(source, importer) {
      if (!source.endsWith('dompurify/dompurify.js') || !importer?.includes('monaco-editor')) return null
      replaced = true
      return this.resolve('dompurify', undefined, { skipSelf: true })
    },
    buildEnd(error) {
      if (!error && !replaced) this.error("Monaco's DOMPurify copy was not found; update patchedMonacoSanitizer")
    },
  }
}

// https://vite.dev/config/
export default defineConfig({
  plugins: [
    react(),
    patchedMonacoSanitizer(),
    // Bundle size visualization, opt-in via `ANALYZE=true npm run build`.
    // Only active for production builds (never the dev server), and only
    // when explicitly requested, so it has zero effect on normal dev/build.
    process.env.ANALYZE === 'true' &&
      visualizer({
        filename: 'dist/stats.html',
        title: 'PrismNote frontend bundle',
        gzipSize: true,
        brotliSize: true,
        template: 'treemap',
      }),
  ],
  optimizeDeps: {
    include: ['@reduxjs/toolkit', 'react-redux'],
  },
  server: {
    // Proxy API + WebSocket calls to the PrismNote Rust backend (port 8000),
    // so cell execution, terminal, search, connectors, etc. work from the dev
    // server instead of 404-ing against Vite. The Host header is passed on
    // unchanged: the backend refuses requests whose Origin differs from it.
    proxy: {
      '/api': {
        target: 'http://localhost:8000',
        ws: true,
      },
      '/ws': {
        target: 'ws://localhost:8000',
        ws: true,
      },
    },
  },
})
