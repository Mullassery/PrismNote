import { useEffect, useState } from 'react'
import axios from 'axios'

/** The Python that runs the cells, e.g. "Python 3.12.4"; null if there is none
 * and empty while not known. */
export function usePythonVersion(): string | null {
  const [version, setVersion] = useState<string | null>('')
  useEffect(() => {
    axios
      .get<{ version: string | null }>('/api/kernel/python')
      .then((r) => setVersion(r.data.version))
      .catch(() => {})
  }, [])
  return version
}
