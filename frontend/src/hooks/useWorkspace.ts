import axios from 'axios'
import { create } from 'zustand'
import { getReduxDispatch } from './useNotebookRedux'
import { openNotebook } from '../store/notebookSlice'
import { fromIpynb, idForFile } from '../lib/ipynb'
import { isIpynbRaw } from '../types/notebook'

// Minimal workspace store backed by the File System Access API. Holds the
// root directory handle the user opened so the Explorer can browse the real
// local filesystem (lazy) and File ▸ Save can write back.

export interface WorkspaceStore {
  rootHandle: FileSystemDirectoryHandle | null
  rootName: string
  /** bump to force the tree to re-read (after create/delete) */
  rev: number
  supported: boolean
  openFolder: () => Promise<void>
  refresh: () => void
  setRoot: (h: FileSystemDirectoryHandle) => void
}

const supported = typeof window.showDirectoryPicker === 'function'

export const useWorkspace = create<WorkspaceStore>((set) => ({
  rootHandle: null,
  rootName: '',
  rev: 0,
  supported,
  setRoot: (h) => set({ rootHandle: h, rootName: h.name, rev: Date.now() }),
  refresh: () => set({ rev: Date.now() }),
  openFolder: async () => {
    if (!supported || !window.showDirectoryPicker) {
      alert('Your browser does not support the File System Access API. Use Chrome/Edge.')
      return
    }
    try {
      const handle = await window.showDirectoryPicker({ mode: 'readwrite' })
      set({ rootHandle: handle, rootName: handle.name, rev: Date.now() })
    } catch (err: unknown) {
      if (err instanceof Error && err.name === 'AbortError') return // user cancelled — fine
      const message = err instanceof Error ? err.message : String(err)
      alert(
        'Could not open the folder picker.\n\n' +
          message +
          '\n\nThe native folder picker only appears in a normal Chrome window — it cannot show inside an automated/preview browser.'
      )
    }
  },
}))

/** Open a picked .ipynb file. Saving it later writes back to the same file. */
export async function openNotebookHandle(handle: FileSystemFileHandle) {
  try {
    const data: unknown = JSON.parse(await (await handle.getFile()).text())
    if (!isIpynbRaw(data)) throw new Error('not a notebook')
    getReduxDispatch()(openNotebook(fromIpynb(data, await idForFile(handle), handle.name)))
  } catch (e) {
    alert(`Could not open ${handle.name}: ${e instanceof Error ? e.message : e}`)
  }
}

/** Open a .ipynb file of the server's computer. */
export async function openServerNotebook(path: string, name: string) {
  const res = await axios.get<{ content: string }>('/api/fs/read', { params: { path } })
  const data: unknown = JSON.parse(res.data.content)
  if (!isIpynbRaw(data)) throw new Error('Not a valid notebook')
  getReduxDispatch()(openNotebook(fromIpynb(data, `local-${path}`, name)))
}

/** Ask for a .ipynb file and open it. */
export async function openNotebookFile() {
  if (typeof window.showOpenFilePicker !== 'function') {
    alert('Your browser does not support file open. Use Chrome/Edge.')
    return
  }
  let handle: FileSystemFileHandle
  try {
    ;[handle] = await window.showOpenFilePicker({
      types: [{ description: 'Notebook', accept: { 'application/json': ['.ipynb', '.json'] } }],
    })
  } catch {
    return // cancelled
  }
  await openNotebookHandle(handle)
}

/** Save arbitrary text to disk via the Save dialog (falls back to download). */
export async function saveTextAs(suggestedName: string, text: string) {
  if (typeof window.showSaveFilePicker === 'function') {
    try {
      const handle = await window.showSaveFilePicker({ suggestedName })
      const w = await handle.createWritable()
      await w.write(text)
      await w.close()
      return
    } catch {
      return
    }
  }
  const blob = new Blob([text], { type: 'text/plain' })
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = suggestedName
  a.click()
  URL.revokeObjectURL(a.href)
}

/** Save arbitrary JSON to disk via the Save dialog. */
export async function saveJsonAs(suggestedName: string, data: unknown) {
  const json = JSON.stringify(data, null, 2)
  if (typeof window.showSaveFilePicker === 'function') {
    try {
      const handle = await window.showSaveFilePicker({
        suggestedName,
        types: [{ description: 'Notebook', accept: { 'application/json': ['.ipynb'] } }],
      })
      const w = await handle.createWritable()
      await w.write(json)
      await w.close()
      return
    } catch {
      return
    }
  }
  // fallback: trigger a download
  const blob = new Blob([json], { type: 'application/json' })
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = suggestedName
  a.click()
  URL.revokeObjectURL(a.href)
}
