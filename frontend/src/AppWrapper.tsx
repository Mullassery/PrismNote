import axios from 'axios'
import { useAuth } from './hooks/useAuth'
import App from './App'
import Login from './pages/Login'

// A session that ends while the page is open: go to the sign-in page.
axios.interceptors.response.use(undefined, async (error) => {
  if (axios.isAxiosError(error) && error.response?.status === 401) {
    const status = await fetch('/api/auth/status').then((r) => r.json()).catch(() => null)
    if (status?.login_required && !status.user) window.location.reload()
  }
  return Promise.reject(error)
})

/** The app, or the sign-in page if the server needs one first. */
export default function AppWrapper() {
  const { status, user, isLoading } = useAuth()

  if (isLoading) {
    return (
      <div className="min-h-screen flex items-center justify-center pn-app">
        <div className="text-center">
          <div className="w-8 h-8 mx-auto border-2 border-blue-500/30 border-t-blue-500 rounded-full animate-spin" />
          <p className="mt-4 pn-faint">Loading...</p>
        </div>
      </div>
    )
  }
  if (status?.login_required && !user) return <Login status={status} />
  return <App />
}
