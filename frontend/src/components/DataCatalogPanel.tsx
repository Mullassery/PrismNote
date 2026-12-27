import { useCallback, useEffect, useState } from 'react'
import { Search, Tag, Database, Lock, RefreshCw, Trash2, X, Check, Plus } from 'lucide-react'
import {
  addCheck, listCatalog, removeCheck, removeFromCatalog, runChecks, scanNotebook, searchCatalog, setSensitivity,
  type CatalogEntry, type CheckResult, type CheckType, type Sensitivity,
} from '../api/catalog'
import { useNotebookStore } from '../hooks/useNotebookRedux'
import { apiErrorMessage } from '../lib/errors'

interface DataCatalogPanelProps {
  notebookId?: string
  /** Entry to show first. */
  selected?: string | null
  onViewLineage: (entry: CatalogEntry) => void
  onClose: () => void
}

type Filter = 'all' | 'pii' | 'public' | 'recent'
const FILTERS: Record<Filter, string> = { all: 'All', pii: 'Personal data', public: 'Public', recent: 'Recent' }
const RECENT_MS = 7 * 24 * 60 * 60 * 1000

const CHECKS: Record<CheckType, string> = {
  not_null: 'Has no empty values',
  unique: 'Has no repeated values',
  positive: 'Is above zero',
  in_range: 'Is between',
  pattern: 'Matches a pattern',
  custom: 'SQL condition holds',
}

const field = 'px-2 py-1 rounded pn-solid-bg border pn-bd pn-text text-[12px] outline-none focus:border-blue-500'

function QualityChecks({ entry }: { entry: CatalogEntry }) {
  const [results, setResults] = useState<CheckResult[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [type, setType] = useState<CheckType>('not_null')
  const [column, setColumn] = useState(entry.column_details[0]?.name ?? '')
  const [min, setMin] = useState('')
  const [max, setMax] = useState('')
  const [rule, setRule] = useState('')

  const act = useCallback(async (change?: () => Promise<unknown>) => {
    setBusy(true)
    setError(null)
    try {
      await change?.()
      setResults(await runChecks(entry.catalog_id))
    } catch (e) {
      setError(apiErrorMessage(e, 'Could not run the checks'))
    } finally {
      setBusy(false)
    }
  }, [entry.catalog_id])

  useEffect(() => { void act() }, [act])

  const add = () =>
    act(() =>
      addCheck(entry.catalog_id, {
        assertion_type: type,
        column: type === 'custom' ? undefined : column,
        min: type === 'in_range' && min !== '' ? Number(min) : undefined,
        max: type === 'in_range' && max !== '' ? Number(max) : undefined,
        pattern: type === 'pattern' ? rule : undefined,
        sql_rule: type === 'custom' ? rule : undefined,
      })
    )
  const incomplete =
    type === 'custom' || type === 'pattern' ? !rule.trim() : type === 'in_range' ? min === '' && max === '' : false

  return (
    <div className="space-y-2">
      <div className="flex items-center gap-2 text-sm font-semibold pn-text">
        Quality checks
        <button onClick={() => act()} title="Run the checks" className="pn-muted hover:pn-text">
          <RefreshCw size={12} className={busy ? 'animate-spin' : ''} />
        </button>
      </div>
      {error && <div className="text-xs text-rose-400">{error}</div>}
      {results?.length === 0 && <div className="text-xs pn-faint">No checks yet.</div>}
      {results?.map((r) => (
        <div key={r.assertion_id} className="flex items-start gap-2 text-xs pn-text">
          {r.passed ? <Check size={13} className="text-emerald-500 mt-0.5" /> : <X size={13} className="text-rose-400 mt-0.5" />}
          <span className="flex-1">
            {r.assertion_name}
            {!r.passed && (
              <span className="text-rose-400"> — {r.error_message || `${r.failed_count} of ${r.total_count} rows fail`}</span>
            )}
          </span>
          <button onClick={() => act(() => removeCheck(r.assertion_id))} title="Remove this check" className="pn-faint hover:text-rose-400">
            <Trash2 size={12} />
          </button>
        </div>
      ))}
      <div className="flex flex-wrap items-center gap-2">
        {type !== 'custom' && (
          <select aria-label="Column to check" value={column} onChange={(e) => setColumn(e.target.value)} className={field}>
            {entry.column_details.map((c) => <option key={c.name}>{c.name}</option>)}
          </select>
        )}
        <select aria-label="Check" value={type} onChange={(e) => setType(e.target.value as CheckType)} className={field}>
          {Object.entries(CHECKS).map(([id, label]) => <option key={id} value={id}>{label}</option>)}
        </select>
        {type === 'in_range' && (
          <>
            <input type="number" value={min} onChange={(e) => setMin(e.target.value)} placeholder="lowest" className={`${field} w-24`} />
            <input type="number" value={max} onChange={(e) => setMax(e.target.value)} placeholder="highest" className={`${field} w-24`} />
          </>
        )}
        {(type === 'pattern' || type === 'custom') && (
          <input
            value={rule}
            onChange={(e) => setRule(e.target.value)}
            placeholder={type === 'pattern' ? 'regular expression' : 'e.g. price > cost'}
            className={`${field} flex-1`}
          />
        )}
        <button onClick={add} disabled={busy || incomplete} className="flex items-center gap-1 px-2 py-1 rounded bg-blue-500 text-white text-xs disabled:opacity-50">
          <Plus size={12} /> Add check
        </button>
      </div>
    </div>
  )
}

export default function DataCatalogPanel({ notebookId, selected, onViewLineage, onClose }: DataCatalogPanelProps) {
  const [entries, setEntries] = useState<CatalogEntry[]>([])
  const [query, setQuery] = useState('')
  const [filter, setFilter] = useState<Filter>('all')
  const [selectedId, setSelectedId] = useState(selected ?? null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [reload, setReload] = useState(0)
  const { library, notebooks, refreshLibrary } = useNotebookStore()
  useEffect(() => refreshLibrary(), [refreshLibrary])
  const from = (e: CatalogEntry) => [...notebooks, ...library].find((n) => n.id === e.notebook_id)?.name
  const [now] = useState(() => Date.now())

  useEffect(() => { if (selected) setSelectedId(selected) }, [selected])

  useEffect(() => {
    let current = true
    const timer = setTimeout(async () => {
      try {
        const found = await (query.trim() ? searchCatalog(query.trim()) : listCatalog())
        if (current) { setEntries(found); setError(null) }
      } catch (e) {
        if (current) setError(apiErrorMessage(e, 'Could not load the catalog'))
      } finally {
        if (current) setLoading(false)
      }
    }, query ? 150 : 0)
    return () => { current = false; clearTimeout(timer) }
  }, [query, reload])

  const change = async (action: () => Promise<unknown>) => {
    setLoading(true)
    try {
      await action()
      setReload((n) => n + 1)
    } catch (e) {
      setError(apiErrorMessage(e, 'That did not work'))
      setLoading(false)
    }
  }

  const age = (e: CatalogEntry) => now - new Date(e.updated_at).getTime()
  const shown = entries.filter((e) =>
    filter === 'pii' ? e.pii_indicators
      : filter === 'public' ? e.sensitivity === 'public'
      : filter === 'recent' ? age(e) < RECENT_MS
      : true
  )
  if (filter === 'recent') shown.sort((a, b) => age(a) - age(b))
  const entry = entries.find((e) => e.catalog_id === selectedId)
  const size = (e: CatalogEntry) =>
    `${e.columns} columns${e.row_count == null ? '' : ` · ${e.row_count.toLocaleString()} rows`}`

  return (
    <div className="h-full flex flex-col pn-solid-bg">
      <div className="p-4 border-b pn-bd">
        <div className="flex items-center gap-2 mb-3">
          <Database size={16} className="text-sky-400" />
          <h2 className="font-bold pn-text flex-1">Data Catalog</h2>
          <button
            onClick={() => notebookId && change(() => scanNotebook(notebookId))}
            disabled={!notebookId || loading}
            title={notebookId ? 'Add the DataFrames of the open notebook' : 'Open a notebook first'}
            className="flex items-center gap-1 px-2 py-1 rounded bg-blue-500 text-white text-xs disabled:opacity-50"
          >
            <RefreshCw size={12} className={loading ? 'animate-spin' : ''} /> Scan this notebook
          </button>
          <button onClick={onClose} title="Close" className="p-1 pn-hover pn-muted rounded"><X size={16} /></button>
        </div>
        <div className="flex items-center gap-2 pn-solid-bg rounded-lg px-3 py-2 border pn-bd">
          <Search size={14} className="pn-faint" />
          <input
            type="text"
            placeholder="Search tables, columns, tags…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            className="flex-1 bg-transparent outline-none text-sm pn-text"
          />
        </div>
        <div className="flex gap-2 mt-3 text-[11px]">
          {(Object.keys(FILTERS) as Filter[]).map((f) => (
            <button
              key={f}
              onClick={() => setFilter(f)}
              aria-pressed={filter === f}
              className={`px-2 py-1 rounded transition ${filter === f ? 'prism-bg text-white' : 'bg-[var(--pn-hover)] pn-muted'}`}
            >
              {FILTERS[f]}
            </button>
          ))}
        </div>
        {error && <div className="mt-2 text-xs text-rose-400">{error}</div>}
      </div>

      <div className="flex-1 flex overflow-hidden">
        <div className="w-64 shrink-0 border-r pn-bd overflow-y-auto">
          {shown.length === 0 && (
            <div className="p-4 text-center pn-faint text-sm">
              {loading ? 'Loading…' : entries.length || query ? 'No tables found' : 'Nothing here yet. Run a cell that makes a DataFrame, then scan the notebook.'}
            </div>
          )}
          {shown.map((e) => (
            <button
              key={e.catalog_id}
              onClick={() => setSelectedId(e.catalog_id)}
              className={`w-full text-left p-3 pn-hover border-b pn-bd border-l-2 ${selectedId === e.catalog_id ? 'border-l-blue-500 bg-[var(--pn-hover)]' : 'border-l-transparent'}`}
            >
              <div className="flex items-center gap-2">
                <span className="flex-1 font-medium text-sm pn-text truncate">{e.table_name}</span>
                {e.pii_indicators && <Lock size={13} className="text-red-400 shrink-0" />}
              </div>
              <div className="text-[11px] pn-faint mt-0.5">{size(e)}</div>
              {from(e) && <div className="text-[11px] pn-faint truncate">in {from(e)}</div>}
            </button>
          ))}
        </div>

        {entry ? (
          <div className="flex-1 overflow-y-auto p-4 space-y-4">
            <div>
              <h3 className="text-lg font-bold pn-text">{entry.table_name}</h3>
              {entry.description && <p className="text-sm pn-muted">{entry.description}</p>}
              <div className="mt-1 text-xs pn-faint">
                {entry.source_type} · {size(entry)} · updated {new Date(entry.updated_at).toLocaleDateString()}
              </div>
              {entry.tags.length > 0 && (
                <div className="flex gap-2 flex-wrap mt-2">
                  {entry.tags.map((tag) => (
                    <span key={tag} className="text-xs px-2 py-0.5 rounded bg-[var(--pn-hover)] pn-muted"><Tag size={11} className="inline mr-1" />{tag}</span>
                  ))}
                </div>
              )}
            </div>

            <div className="flex items-center gap-2 text-xs pn-muted">
              <label htmlFor="pn-sensitivity">Sensitivity</label>
              <select
                id="pn-sensitivity"
                value={entry.sensitivity ?? ''}
                onChange={(e) => change(() => setSensitivity(entry.catalog_id, e.target.value as Sensitivity))}
                className={field}
              >
                <option value="" disabled>Not set</option>
                {['public', 'internal', 'confidential', 'restricted'].map((s) => <option key={s}>{s}</option>)}
              </select>
              {entry.pii_indicators && <span className="text-red-400 flex items-center gap-1"><Lock size={12} /> Has columns that look like personal data</span>}
            </div>

            <div className="space-y-1">
              <div className="text-sm font-semibold pn-text">Columns</div>
              <div className="max-h-60 overflow-y-auto">
                {entry.column_details.map((c) => (
                  <div key={c.name} className="flex items-center gap-3 py-1 border-b pn-bd text-xs">
                    <span className="font-mono pn-text flex-1 truncate">{c.name}</span>
                    {c.pii_category && <span className="text-red-400 flex items-center gap-1"><Lock size={11} /> {c.pii_category}</span>}
                    <span className="pn-faint">{c.data_type}</span>
                  </div>
                ))}
              </div>
            </div>

            <QualityChecks key={entry.catalog_id} entry={entry} />

            <div className="flex gap-2 pt-2">
              <button
                onClick={() => onViewLineage(entry)}
                disabled={!entry.notebook_id}
                className="px-3 py-1.5 rounded-lg bg-[var(--pn-hover)] pn-text text-sm disabled:opacity-50"
              >
                View lineage
              </button>
              <button
                onClick={() => change(() => removeFromCatalog(entry.catalog_id))}
                className="px-3 py-1.5 rounded-lg bg-[var(--pn-hover)] text-rose-400 text-sm"
              >
                Remove from catalog
              </button>
            </div>
          </div>
        ) : (
          <div className="flex-1 flex items-center justify-center pn-faint text-sm">Select a table to view details</div>
        )}
      </div>
    </div>
  )
}
