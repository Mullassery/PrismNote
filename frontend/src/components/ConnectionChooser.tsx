import { useEffect, useState } from 'react'
import { Database, X } from 'lucide-react'
import { listDatabases, type DbConnection } from '../api/data'
import { apiErrorMessage } from '../lib/errors'

interface ConnectionChooserProps {
  onChoose: (connection: DbConnection) => void
  onAdd: () => void
  onClose: () => void
}

/** Shown in place of the Relationship Map until there is a database to draw. */
export default function ConnectionChooser({ onChoose, onAdd, onClose }: ConnectionChooserProps) {
  const [connections, setConnections] = useState<DbConnection[] | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    listDatabases().then(setConnections, (e) => setError(apiErrorMessage(e, 'Could not load the databases')))
  }, [])

  return (
    <div className="w-96 shrink-0 flex flex-col pn-surface border-l pn-bd">
      <div className="h-10 flex items-center justify-between px-4 border-b pn-bd">
        <span className="text-sm font-semibold pn-text">Relationship Map</span>
        <button onClick={onClose} title="Close" className="p-1 pn-hover pn-muted rounded"><X size={16} /></button>
      </div>
      <div className="p-4 space-y-2 text-sm">
        {error && <p className="text-rose-400">{error}</p>}
        {connections && (
          <p className="pn-muted">
            {connections.length ? 'Choose a database to see how its tables connect.' : 'There is no database connected yet.'}
          </p>
        )}
        {connections?.map((c) => (
          <button key={c.id} onClick={() => onChoose(c)} className="w-full flex items-center gap-2 px-3 py-2 rounded-lg border pn-bd pn-hover pn-text text-left">
            <Database size={14} className="pn-faint" /> {c.name}
            <span className="ml-auto text-xs pn-faint">{c.db_type}</span>
          </button>
        ))}
        {connections?.length === 0 && (
          <button onClick={onAdd} className="px-3 py-1.5 rounded-lg bg-blue-500 text-white">Add a database</button>
        )}
      </div>
    </div>
  )
}
