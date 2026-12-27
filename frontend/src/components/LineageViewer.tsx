import { useEffect, useState } from 'react'
import { ArrowDown, ArrowUp, RefreshCw } from 'lucide-react'
import { notebookLineage, type Lineage } from '../api/catalog'
import { follow } from '../lib/lineage'
import { getNotebookState } from '../hooks/useNotebookRedux'
import { apiErrorMessage } from '../lib/errors'

interface LineageViewerProps {
  notebookId?: string
  /** Table to start with. */
  table?: string | null
}

const select = 'px-2 py-1 rounded pn-solid-bg border pn-bd pn-text text-[12px] outline-none focus:border-blue-500'

/** Where each column of the notebook's tables comes from, and what uses it. */
export default function LineageViewer({ notebookId, table: initialTable }: LineageViewerProps) {
  const [lineage, setLineage] = useState<Lineage | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [loading, setLoading] = useState(false)
  const [reload, setReload] = useState(0)
  const [table, setTable] = useState(initialTable ?? '')
  const [column, setColumn] = useState('')

  useEffect(() => {
    if (!initialTable) return
    setTable(initialTable)
    setColumn('')
  }, [initialTable])

  useEffect(() => {
    const notebook = getNotebookState().currentNotebook
    setLineage(null)
    setError(null)
    if (!notebook || notebook.id !== notebookId) return
    let current = true
    setLoading(true)
    notebookLineage(notebook)
      .then((l) => current && setLineage(l))
      .catch((e) => current && setError(apiErrorMessage(e, 'Could not read the lineage')))
      .finally(() => current && setLoading(false))
    return () => {
      current = false
    }
  }, [notebookId, reload])

  if (!notebookId) return <div className="p-3 pn-faint">Open a notebook to see where its columns come from.</div>

  const columns = lineage?.tables.find((t) => t.name === table)?.columns ?? []
  const start = { table_id: table, column_name: column }
  const picked = lineage && table && column
  const directions = [
    { id: 'upstream', title: 'Comes from', Icon: ArrowUp, none: 'No source found: it is read or made here.' },
    { id: 'downstream', title: 'Used by', Icon: ArrowDown, none: 'Nothing else uses it.' },
  ] as const

  return (
    <div className="p-3 pn-text space-y-3">
      <div className="flex items-center gap-2">
        <select
          aria-label="Table"
          value={table}
          onChange={(e) => { setTable(e.target.value); setColumn('') }}
          className={select}
        >
          <option value="">Choose a table…</option>
          {lineage?.tables.map((t) => <option key={t.name}>{t.name}</option>)}
        </select>
        <select
          aria-label="Column"
          value={column}
          onChange={(e) => setColumn(e.target.value)}
          disabled={!columns.length}
          className={`${select} disabled:opacity-50`}
        >
          <option value="">Choose a column…</option>
          {columns.map((c) => <option key={c}>{c}</option>)}
        </select>
        <button onClick={() => setReload((n) => n + 1)} className="flex items-center gap-1 text-[11px] pn-muted hover:pn-text">
          <RefreshCw size={11} className={loading ? 'animate-spin' : ''} /> Refresh
        </button>
      </div>
      {error && <div className="text-rose-400">{error}</div>}
      {lineage && !lineage.tables.length && (
        <div className="pn-faint">No tables yet: run a cell that makes a DataFrame, then refresh.</div>
      )}
      {picked && (
        <div className="grid grid-cols-2 gap-4">
          {directions.map(({ id, title, Icon, none }) => {
            const steps = follow(lineage.edges, start, id)
            return (
              <div key={id} data-testid={`lineage-${id}`}>
                <div className="flex items-center gap-1 text-[11px] pn-faint mb-1"><Icon size={11} /> {title}</div>
                {!steps.length && <div className="pn-faint">{none}</div>}
                {steps.map((s) => (
                  <button
                    key={`${s.table_id}.${s.column_name}`}
                    onClick={() => { setTable(s.table_id); setColumn(s.column_name) }}
                    className="block w-full text-left py-0.5 pn-hover rounded"
                    style={{ paddingLeft: (s.distance - 1) * 16 + 4 }}
                  >
                    <span className="text-blue-400">{s.table_id}.{s.column_name}</span>
                    {s.operation && <span className="pn-faint"> · {s.operation}</span>}
                  </button>
                ))}
              </div>
            )
          })}
        </div>
      )}
      {!picked && lineage && lineage.tables.length > 0 && (
        <div className="pn-faint">Lineage is read from the notebook's code, for pandas and SQL steps it recognizes.</div>
      )}
    </div>
  )
}
