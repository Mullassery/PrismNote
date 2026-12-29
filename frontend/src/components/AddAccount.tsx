import { useState, type FormEvent } from 'react'
import { Loader2 } from 'lucide-react'

const FIELD = 'flex-1 min-w-0 text-[12px] px-2 py-1 rounded-lg pn-solid-bg border pn-bd pn-text outline-none focus:border-blue-500/60'

/** For an administrator: let someone else sign in to this PrismNote. */
export default function AddAccount() {
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [busy, setBusy] = useState(false)
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null)

  const add = async (e: FormEvent) => {
    e.preventDefault()
    setBusy(true)
    setResult(null)
    try {
      const response = await fetch('/api/auth/register', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ email, password }),
      })
      const data = await response.json().catch(() => ({}))
      if (!response.ok) throw new Error(data.error || 'Could not add the account')
      setResult({ ok: true, text: `${email} can sign in now` })
      setEmail('')
      setPassword('')
    } catch (err) {
      setResult({ ok: false, text: err instanceof Error ? err.message : 'Could not add the account' })
    } finally {
      setBusy(false)
    }
  }

  return (
    <form onSubmit={add} className="py-2.5" autoComplete="off">
      <div className="text-[13px] pn-text">Add an account</div>
      <div className="text-[12px] pn-faint mb-2">Accounts share the databases, scheduled jobs and AI settings. Anyone who can run cells can read this computer's files. Passwords need 12 characters or more.</div>
      <div className="flex gap-2">
        <input type="email" required aria-label="Email of the new account" placeholder="Email" autoComplete="off"
          value={email} onChange={(e) => setEmail(e.target.value)} className={FIELD} />
        <input type="password" required minLength={12} aria-label="Password of the new account" placeholder="First password" autoComplete="new-password"
          value={password} onChange={(e) => setPassword(e.target.value)} className={FIELD} />
        <button type="submit" disabled={busy} className="px-3 py-1 rounded-lg text-[12px] prism-bg text-white disabled:opacity-50 flex items-center gap-1">
          {busy && <Loader2 size={12} className="animate-spin" />} Add
        </button>
      </div>
      {result && <div role="status" className={`text-[12px] mt-2 ${result.ok ? 'text-emerald-400' : 'text-rose-400'}`}>{result.text}</div>}
    </form>
  )
}
