import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import axios from 'axios'
import { getReduxDispatch, startAutoSave } from '../hooks/useNotebookRedux'
import { openNotebook, updateCell } from '../store/notebookSlice'
import { sanitizeForAI } from '../hooks/useAIContext'
import type { Notebook } from '../types/notebook'

const notebook = (id: string): Notebook => ({
  id,
  name: id,
  metadata: {},
  cells: [{ id: `${id}-1`, cell_type: 'code', source: [], outputs: [], execution_count: null, metadata: {} }],
})
const edit = (text: string) => getReduxDispatch()(updateCell({ index: 0, updates: { source: [text] } }))

describe('auto-save', () => {
  const stored = new Map<string, string>()

  beforeEach(() => {
    // These tests run without a browser.
    vi.stubGlobal('localStorage', { getItem: (k: string) => stored.get(k) ?? null })
    vi.useFakeTimers()
    vi.spyOn(axios, 'put').mockResolvedValue({ data: {} })
  })
  afterEach(() => {
    vi.useRealTimers()
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
    stored.clear()
  })

  it('saves an edited notebook even after switching to another', async () => {
    stored.set('pn-save-automatically', 'true')
    const stop = startAutoSave()
    getReduxDispatch()(openNotebook(notebook('a')))
    edit('x = 1')
    edit('x = 12')
    getReduxDispatch()(openNotebook(notebook('b')))
    await vi.runAllTimersAsync()
    stop()
    expect(vi.mocked(axios.put).mock.calls).toHaveLength(1)
    const [url, body] = vi.mocked(axios.put).mock.calls[0] as [string, { notebook: Notebook }]
    expect(url).toContain('/notebooks/a')
    expect(body.notebook.cells[0].source).toEqual(['x = 12'])
  })

  it('does nothing unless turned on', async () => {
    const stop = startAutoSave()
    getReduxDispatch()(openNotebook(notebook('c')))
    edit('x')
    await vi.runAllTimersAsync()
    stop()
    expect(axios.put).not.toHaveBeenCalled()
  })
})

describe('sanitizeForAI', () => {
  it('hides secrets', () => {
    for (const [text, secret] of [
      ['api_key = "abc123"', 'abc123'],
      ['OPENAI_API_KEY=sk-abc', 'sk-abc'],
      ["aws_secret_access_key='wJalr'", 'wJalr'],
      ['key="0123456789abcdef0123"', '0123456789abcdef'],
      ['password = "hunter2"', 'hunter2'],
      ['postgresql://me:pw1@host/db', 'pw1'],
    ]) {
      expect(sanitizeForAI(text)).not.toContain(secret)
    }
  })

  it('leaves code alone', () => {
    const code = "sorted(rows, key=len)\ndf.sort_values(key=lambda s: s)\npd.read_hdf('f.h5', key='data')"
    expect(sanitizeForAI(code)).toBe(code)
  })
})
