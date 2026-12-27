import { useEffect, useState } from 'react'

export interface User {
  user_id: string
  email: string
  roles: string[]
  /** The person at this computer, when no sign-in is needed. */
  local: boolean
}

export interface AuthStatus {
  user: User | null
  login_required: boolean
  can_register: boolean
  google_client_id: string | null
}

/** Who is signed in. The browser keeps the session in a cookie that scripts
 * cannot read, so every request carries it without further work here. */
export function useAuth() {
  const [status, setStatus] = useState<AuthStatus | null>(null)
  const [isLoading, setIsLoading] = useState(true)

  useEffect(() => {
    fetch('/api/auth/status')
      .then((r) => (r.ok ? (r.json() as Promise<AuthStatus>) : null))
      .then(setStatus)
      .catch(() => setStatus(null)) // server not up yet: the app says so itself
      .finally(() => setIsLoading(false))
  }, [])

  const logout = async () => {
    await fetch('/api/auth/logout', { method: 'POST' }).catch(() => undefined)
    window.location.reload()
  }

  return { user: status?.user ?? null, status, isLoading, logout }
}
