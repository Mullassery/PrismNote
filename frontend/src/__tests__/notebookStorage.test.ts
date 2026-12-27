import { afterEach, describe, expect, it, vi } from 'vitest'
import { configureStore } from '@reduxjs/toolkit'
import axios from 'axios'
import reducer, {
  closeNotebook,
  executeCell,
  openNotebook,
  renameNotebook,
  saveNotebook,
  updateCell,
} from '../store/notebookSlice'
import { hasUnsavedChanges } from '../store/notebookSelectors'
import { useExecutionMinimapStore } from '../hooks/useExecutionMinimap'
import { fromIpynb, idForFile, notebookUrl, toIpynb } from '../lib/ipynb'
import type { Notebook } from '../types/notebook'

const notebook = (id: string): Notebook => ({
  id,
  name: id,
  metadata: {},
  cells: [{ id: 'c1', cell_type: 'code', source: ['x'], outputs: [], execution_count: null, metadata: {} }],
})
const setup = () => configureStore({ reducer: { notebook: reducer } })

afterEach(() => vi.restoreAllMocks())

describe('open notebooks', () => {
  it('closing removes a notebook from the screen without deleting its file', () => {
    const del = vi.spyOn(axios, 'delete')
    const store = setup()
    store.dispatch(openNotebook(notebook('a')))
    store.dispatch(closeNotebook('a'))
    expect(store.getState().notebook.currentNotebook).toBeNull()
    expect(store.getState().notebook.notebooks).toEqual([])
    expect(del).not.toHaveBeenCalled()
  })

  it('switching notebooks keeps unsaved edits', () => {
    const store = setup()
    store.dispatch(openNotebook(notebook('a')))
    store.dispatch(updateCell({ index: 0, updates: { source: ['edited'] } }))
    store.dispatch(openNotebook(notebook('b')))
    store.dispatch(openNotebook(notebook('a'))) // reopened from disk
    expect(store.getState().notebook.currentNotebook?.cells[0].source).toEqual(['edited'])
  })

  it('tracks unsaved changes through edit, rename and save', async () => {
    vi.spyOn(axios, 'put').mockResolvedValue({ data: {} })
    const store = setup()
    const dirty = () => hasUnsavedChanges(store.getState(), 'a')
    const save = () => store.dispatch(saveNotebook(store.getState().notebook.currentNotebook!))
    store.dispatch(openNotebook(notebook('a')))
    expect(dirty()).toBe(false)
    store.dispatch(updateCell({ index: 0, updates: { source: ['edited'] } }))
    expect(dirty()).toBe(true)
    await save()
    expect(dirty()).toBe(false)
    store.dispatch(renameNotebook('new name'))
    expect(dirty()).toBe(true)
  })

  it('a failed save stays unsaved', async () => {
    vi.spyOn(axios, 'put').mockRejectedValue(new Error('disk full'))
    const store = setup()
    store.dispatch(openNotebook(notebook('a')))
    store.dispatch(renameNotebook('b'))
    await store.dispatch(saveNotebook(store.getState().notebook.currentNotebook!))
    expect(hasUnsavedChanges(store.getState(), 'a')).toBe(true)
  })
})

describe('running a cell', () => {
  const run = (store: ReturnType<typeof setup>) =>
    store.dispatch(executeCell({ notebookId: 'a', cellId: 'c1', code: 'x' }))

  it('puts the result in its own notebook after switching away', async () => {
    vi.spyOn(axios, 'post').mockResolvedValue({
      status: 200,
      data: { execution_count: 3, outputs: [{ output_type: 'stream', text: ['hi'] }] },
    })
    const store = setup()
    store.dispatch(openNotebook(notebook('a')))
    const running = run(store)
    store.dispatch(openNotebook(notebook('b')))
    await running
    expect(store.getState().notebook.notebooks[0].cells[0].execution_count).toBe(3)
    expect(store.getState().notebook.currentNotebook?.cells[0].execution_count).toBeNull()
  })

  it('shows an error when the answer is not a cell result', async () => {
    vi.spyOn(axios, 'post').mockResolvedValue({ status: 200, data: '<!doctype html>' })
    const store = setup()
    store.dispatch(openNotebook(notebook('a')))
    await run(store)
    expect(store.getState().notebook.currentNotebook?.cells[0].outputs[0].output_type).toBe('error')
  })
})

describe('ipynb files', () => {
  it('encodes ids that contain a path', () => {
    expect(notebookUrl('local-/my docs/a.ipynb')).toBe('/api/notebooks/local-%2Fmy%20docs%2Fa.ipynb')
  })

  it('round-trips name, language, connection and other metadata', () => {
    const nb = notebook('a')
    nb.name = 'Sales'
    nb.metadata = { kernelspec: { name: 'python3' } }
    Object.assign(nb.cells[0], { language: 'sql', sqlConnection: 'pg' })
    const again = fromIpynb(toIpynb(nb) as never, 'a', 'file.ipynb')
    expect(again).toMatchObject({ name: 'Sales', metadata: nb.metadata, cells: nb.cells })
  })

  it('accepts text stored as one string and writes valid cell ids', () => {
    const nb = fromIpynb({ cells: [{ source: 'a\nb' }] }, 'a', 'my file.ipynb')
    expect(nb.name).toBe('my file')
    expect(nb.cells[0].source).toEqual(['a\n', 'b'])
    expect(toIpynb(nb).cells[0].id).toMatch(/^[a-zA-Z0-9_-]{1,64}$/)
  })

  it('saves a picked file through its handle, not to the server', async () => {
    const put = vi.spyOn(axios, 'put')
    const write = vi.fn()
    const handle = {
      isSameEntry: async (other: unknown) => other === handle,
      createWritable: async () => ({ write, close: async () => {} }),
    } as unknown as FileSystemFileHandle
    const id = await idForFile(handle)
    expect(await idForFile(handle)).toBe(id)
    await setup().dispatch(saveNotebook(notebook(id)))
    expect(JSON.parse(write.mock.calls[0][0]).nbformat).toBe(4)
    expect(put).not.toHaveBeenCalled()
  })
})

it('minimap state is a stable reference, or React re-renders forever', () => {
  const { getCellState } = useExecutionMinimapStore.getState()
  expect(getCellState('never-run')).toBe(getCellState('never-run'))
})
