import { useState, useEffect, useRef } from 'react'
import { LogIn, Lock, Mail } from 'lucide-react'
import type { AuthStatus } from '../hooks/useAuth'

/** Response passed to the Google Identity Services `callback` — see
 * https://developers.google.com/identity/gsi/web/reference/js-reference#CredentialResponse */
interface GoogleCredentialResponse {
  credential: string
  select_by?: string
}

/** Config accepted by `google.accounts.id.initialize()` — only the fields
 * this file actually passes (Google's real type has many more optional
 * fields; see https://developers.google.com/identity/gsi/web/reference/js-reference#IdConfiguration). */
interface GoogleIdConfiguration {
  client_id: string
  callback: (response: GoogleCredentialResponse) => void
}

/** Options accepted by `google.accounts.id.renderButton()` — see
 * https://developers.google.com/identity/gsi/web/reference/js-reference#GsiButtonConfiguration */
interface GoogleButtonOptions {
  theme?: 'outline' | 'filled_blue' | 'filled_black'
  size?: 'large' | 'medium' | 'small'
  width?: string | number
  type?: 'standard' | 'icon'
  text?: string
  shape?: string
  logo_alignment?: string
}

declare global {
  interface Window {
    google?: {
      accounts: {
        id: {
          initialize: (config: GoogleIdConfiguration) => void
          renderButton: (element: Element, options: GoogleButtonOptions) => void
        }
      }
    }
  }
}

/** Shown when the server needs people to sign in. The session itself is a
 * cookie the server sets, so nothing is stored here. */
export default function Login({ status }: { status: AuthStatus }) {
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [isLoading, setIsLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)
  // Only the very first account can be made here, so start with that.
  const [isRegister, setIsRegister] = useState(status.can_register)
  const [displayName, setDisplayName] = useState('')
  const googleButton = useRef<HTMLDivElement>(null)

  const send = async (endpoint: string, body: object) => {
    setError(null)
    setIsLoading(true)
    try {
      const response = await fetch(endpoint, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
      })
      if (!response.ok) {
        const data = await response.json().catch(() => ({}))
        throw new Error(data.error || 'Could not sign in')
      }
      window.location.reload()
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Could not sign in')
      setIsLoading(false)
    }
  }

  // Google's script is fetched only if the server is set up for it.
  const clientId = status.google_client_id
  useEffect(() => {
    if (!clientId) return
    const script = document.createElement('script')
    script.src = 'https://accounts.google.com/gsi/client'
    script.async = true
    script.onload = () => {
      if (!window.google || !googleButton.current) return
      window.google.accounts.id.initialize({
        client_id: clientId,
        callback: ({ credential }) => send('/api/auth/google', { credential }),
      })
      window.google.accounts.id.renderButton(googleButton.current, { theme: 'filled_black', size: 'large' })
    }
    document.body.appendChild(script)
    return () => script.remove()
  }, [clientId])

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault()
    return isRegister
      ? send('/api/auth/register', { email, password, display_name: displayName })
      : send('/api/auth/login', { email, password })
  }

  return (
    <div className="min-h-screen flex items-center justify-center pn-app px-4">
      <div className="w-full max-w-md">
        {/* Header */}
        <div className="text-center mb-8">
          <div className="inline-flex items-center justify-center w-12 h-12 rounded-lg prism-bg mb-4">
            <LogIn size={24} className="text-white" />
          </div>
          <h1 className="text-2xl font-bold pn-text mb-2">PrismNote</h1>
          <p className="pn-faint text-sm">Data science notebook. Fast. Open source. Works locally.</p>
        </div>

        {/* Form Card */}
        <div className="rounded-lg border pn-bd pn-surface p-8">
          <h2 className="text-lg font-semibold pn-text mb-6">
            {isRegister ? 'Create Account' : 'Sign In'}
          </h2>

          {/* Error Message */}
          {error && (
            <div className="mb-4 p-3 rounded-lg bg-rose-900/20 border border-rose-700/50">
              <p className="text-sm text-rose-300">{error}</p>
            </div>
          )}

          <form onSubmit={handleSubmit} className="space-y-4">
            {/* Display Name (Register only) */}
            {isRegister && (
              <div>
                <label htmlFor="displayName" className="block text-sm pn-faint mb-2">
                  Display Name (optional)
                </label>
                <input
                  id="displayName"
                  type="text"
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  placeholder="John Doe"
                  className="w-full px-4 py-2 rounded-lg bg-white/5 border pn-bd pn-text text-sm focus:border-blue-500 focus:ring-1 focus:ring-blue-500/30 outline-none transition-colors"
                />
              </div>
            )}

            {/* Email */}
            <div>
              <label htmlFor="email" className="block text-sm pn-faint mb-2">
                Email Address
              </label>
              <div className="relative">
                <Mail size={18} className="absolute left-3 top-1/2 -translate-y-1/2 pn-faint pointer-events-none" />
                <input
                  id="email"
                  type="email"
                  value={email}
                  onChange={(e) => setEmail(e.target.value)}
                  placeholder="you@example.com"
                  required
                  className="w-full pl-10 pr-4 py-2 rounded-lg bg-white/5 border pn-bd pn-text text-sm focus:border-blue-500 focus:ring-1 focus:ring-blue-500/30 outline-none transition-colors"
                />
              </div>
            </div>

            {/* Password */}
            <div>
              <label htmlFor="password" className="block text-sm pn-faint mb-2">
                Password
                {isRegister && <span className="text-rose-400 text-xs ml-1">(min 12 characters)</span>}
              </label>
              <div className="relative">
                <Lock size={18} className="absolute left-3 top-1/2 -translate-y-1/2 pn-faint pointer-events-none" />
                <input
                  id="password"
                  type="password"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  autoComplete={isRegister ? 'new-password' : 'current-password'}
                  required
                  minLength={isRegister ? 12 : 1}
                  className="w-full pl-10 pr-4 py-2 rounded-lg bg-white/5 border pn-bd pn-text text-sm focus:border-blue-500 focus:ring-1 focus:ring-blue-500/30 outline-none transition-colors"
                />
              </div>
              {isRegister && (
                <p className="text-xs pn-faint mt-1">
                  Must be at least 12 characters for security
                </p>
              )}
            </div>

            {/* Submit Button */}
            <button
              type="submit"
              disabled={isLoading}
              className="w-full py-2 px-4 rounded-lg prism-bg text-white font-medium text-sm transition-opacity disabled:opacity-50 disabled:cursor-not-allowed hover:opacity-90"
            >
              {isLoading ? (
                <span className="flex items-center justify-center">
                  <div className="w-4 h-4 border-2 border-white/30 border-t-white rounded-full animate-spin mr-2" />
                  {isRegister ? 'Creating account...' : 'Signing in...'}
                </span>
              ) : (
                isRegister ? 'Create Account' : 'Sign In'
              )}
            </button>
          </form>

          {clientId && (
            <div className="mt-6 pt-6 border-t pn-bd/50">
              <div className="pn-faint text-xs text-center mb-4">or continue with</div>
              <div ref={googleButton} className="flex justify-center" />
            </div>
          )}

          {status.can_register ? (
          <div className="text-center mt-6">
            <p className="text-sm pn-faint">
              {isRegister ? 'Already have an account?' : "Don't have an account?"}{' '}
              <button
                onClick={() => {
                  setIsRegister(!isRegister)
                  setError(null)
                  setEmail('')
                  setPassword('')
                  setDisplayName('')
                }}
                className="text-blue-400 hover:text-blue-300 font-medium transition-colors"
              >
                {isRegister ? 'Sign In' : 'Create Account'}
              </button>
            </p>
          </div>
          ) : (
            <p className="text-center mt-6 text-sm pn-faint">Ask an administrator to add an account for you.</p>
          )}
        </div>

        {/* Footer */}
        <div className="mt-8 text-center">
          <p className="text-xs pn-faint">
            Your data stays on your machine. All computations run locally.
          </p>
          <p className="text-xs pn-faint mt-2">
            <a href="https://github.com/Mullassery/PrismNote" className="text-blue-400 hover:text-blue-300">
              Open Source on GitHub
            </a>
          </p>
        </div>
      </div>
    </div>
  )
}
