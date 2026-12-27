// Converting between `.ipynb` files and the in-memory notebook, and knowing
// where each open notebook is saved.

import { cellSourceText, type Cell, type CellLanguage, type CellOutput, type IpynbRaw, type Notebook } from '../types/notebook'
import { LANGUAGES } from './languages'

/** nbformat text is a list of lines or a single string; the app uses lines. */
export function toLines(text: string[] | string | undefined): string[] {
  if (Array.isArray(text)) return text
  return text ? text.split(/(?<=\n)/) : []
}

function prismnoteMeta(metadata: Record<string, unknown> | undefined) {
  const { prismnote, ...rest } = metadata ?? {}
  const ours = (typeof prismnote === 'object' && prismnote !== null ? prismnote : {}) as Record<string, unknown>
  const text = (key: string) => (typeof ours[key] === 'string' ? (ours[key] as string) : undefined)
  return { text, ours, rest }
}

export function fromIpynb(raw: IpynbRaw, id: string, fileName: string): Notebook {
  const seen = new Set<string>()
  const meta = prismnoteMeta(raw.metadata)
  return {
    id,
    name: meta.text('name') ?? fileName.replace(/\.ipynb$/, ''),
    metadata: meta.rest,
    prismnote_metadata: meta.ours,
    cells: (raw.cells ?? []).map((c, i) => {
      const cell = prismnoteMeta(c.metadata)
      const language = cell.text('language')
      const cellId = c.id && !seen.has(c.id) ? c.id : `${fileName}-${i}`
      seen.add(cellId)
      return {
        id: cellId,
        cell_type: c.cell_type ?? 'code',
        source: toLines(c.source),
        outputs: c.outputs ?? [],
        execution_count: c.execution_count ?? null,
        metadata: cell.rest,
        ...(language && language in LANGUAGES ? { language: language as CellLanguage } : {}),
        ...(cell.text('sql_connection') ? { sqlConnection: cell.text('sql_connection') } : {}),
      }
    }),
  }
}

/** Each output type has its own required fields in nbformat. */
function outputToIpynb(o: CellOutput, executionCount: number | null) {
  const data = o.data ?? {}
  const metadata = o.metadata ?? {}
  switch (o.output_type) {
    case 'error':
      return {
        output_type: 'error',
        ename: o.ename ?? 'Error',
        evalue: o.evalue ?? '',
        traceback: o.traceback ?? toLines(o.text),
      }
    case 'execute_result':
      return { output_type: 'execute_result', data, metadata, execution_count: executionCount }
    case 'stream':
      return { output_type: 'stream', name: o.name ?? 'stdout', text: toLines(o.text) }
    default:
      return { output_type: o.output_type, data, metadata }
  }
}

function cellToIpynb(c: Cell, id: string) {
  const ours = {
    ...(c.language ? { language: c.language } : {}),
    ...(c.sqlConnection ? { sql_connection: c.sqlConnection } : {}),
  }
  return {
    id,
    cell_type: c.cell_type,
    metadata: { ...c.metadata, ...(Object.keys(ours).length ? { prismnote: ours } : {}) },
    source: toLines(cellSourceText(c.source)),
    ...(c.cell_type === 'code'
      ? {
          execution_count: c.execution_count ?? null,
          outputs: (c.outputs ?? []).map((o) => outputToIpynb(o, c.execution_count ?? null)),
        }
      : {}),
  }
}

/** The notebook as a valid nbformat 4.5 document. */
export function toIpynb(nb: Notebook) {
  const seen = new Set<string>()
  return {
    cells: nb.cells.map((c, i) => {
      // Cell ids must be unique, 1-64 of [a-zA-Z0-9-_].
      let id = c.id.replace(/[^a-zA-Z0-9-]/g, '_').slice(0, 64)
      if (!id || seen.has(id)) id = `cell-${i}-${Math.random().toString(36).slice(2)}`
      seen.add(id)
      return cellToIpynb(c, id)
    }),
    metadata: { ...nb.metadata, prismnote: { ...nb.prismnote_metadata, name: nb.name } },
    nbformat: 4,
    nbformat_minor: 5,
  }
}

// ── Where a notebook is saved ───────────────────────────────────────────────
// Files picked in the browser can only be written back through their handle,
// so those are kept here by notebook id. Every other notebook is saved by the
// server: by id in its notebooks folder, or `local-<path>` for a file opened
// from the server file browser.

const fileHandles = new Map<string, FileSystemFileHandle>()

export const fileHandleFor = (id: string) => fileHandles.get(id)

/** A stable id for a picked file: the same file always gets the same id. */
export async function idForFile(handle: FileSystemFileHandle): Promise<string> {
  for (const [id, known] of fileHandles) {
    if (await known.isSameEntry(handle)) return id
  }
  const id = `file-${Math.random().toString(36).slice(2)}${Date.now().toString(36)}`
  fileHandles.set(id, handle)
  return id
}

/** API base for a notebook. Ids can hold a file path, so must be encoded. */
export const notebookUrl = (id: string) => `/api/notebooks/${encodeURIComponent(id)}`
