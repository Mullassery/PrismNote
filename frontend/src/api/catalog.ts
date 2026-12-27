import axios from 'axios'
import { notebookUrl } from '../lib/ipynb'
import { cellSourceText, type Notebook } from '../types/notebook'

export type Sensitivity = 'public' | 'internal' | 'confidential' | 'restricted'

export interface CatalogEntry {
  catalog_id: string
  notebook_id: string | null
  table_name: string
  source_type: string
  row_count: number | null
  columns: number
  column_details: {
    name: string
    data_type: string
    nullable: boolean
    pii_category?: string | null
  }[]
  tags: string[]
  description?: string | null
  sensitivity?: Sensitivity | null
  pii_indicators: boolean
  created_at: string
  updated_at: string
}

export const listCatalog = (piiOnly = false) =>
  axios
    .get<{ entries: CatalogEntry[] }>('/api/catalog/list', { params: { pii_only: piiOnly || undefined } })
    .then((r) => r.data.entries)

export const searchCatalog = (q: string) =>
  axios.get<{ results: CatalogEntry[] }>('/api/catalog/search', { params: { q } }).then((r) => r.data.results)

/** Add the notebook's DataFrames to the catalog, or bring them up to date. */
export const scanNotebook = (notebookId: string) => axios.post('/api/catalog/scan', { notebook_id: notebookId })

export const removeFromCatalog = (id: string) => axios.delete(`/api/catalog/${encodeURIComponent(id)}`)

export const setSensitivity = (catalogId: string, sensitivity: Sensitivity) =>
  axios.post('/api/governance/set', { catalog_id: catalogId, sensitivity })

// ── quality checks ──

export type CheckType = 'not_null' | 'unique' | 'positive' | 'in_range' | 'pattern' | 'custom'

export interface NewCheck {
  assertion_type: CheckType
  column?: string
  min?: number
  max?: number
  pattern?: string
  sql_rule?: string
}

export interface CheckResult {
  assertion_id: string
  assertion_name: string
  passed: boolean
  failed_count: number
  total_count: number
  error_message?: string | null
}

export const addCheck = (tableId: string, check: NewCheck) =>
  axios.post('/api/quality/assertion', { table_id: tableId, ...check })

export const removeCheck = (id: string) => axios.delete(`/api/quality/assertion/${encodeURIComponent(id)}`)

export const runChecks = (tableId: string) =>
  axios
    .get<{ results: CheckResult[] }>('/api/quality/run-checks', { params: { table_id: tableId } })
    .then((r) => r.data.results)

// ── lineage ──

export interface ColumnRef {
  table_id: string
  column_name: string
}

export interface Lineage {
  tables: { name: string; columns: string[] }[]
  edges: { source: ColumnRef; target: ColumnRef; operation: string; cell_id?: string }[]
}

/** Which column was made from which, read from the notebook's code. */
export const notebookLineage = (notebook: Notebook) =>
  axios
    .post<Lineage>(`${notebookUrl(notebook.id)}/lineage`, {
      cells: notebook.cells
        .filter((c) => c.cell_type === 'code')
        .map((c) => ({ id: c.id, source: cellSourceText(c.source) })),
    })
    .then((r) => r.data)
