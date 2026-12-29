import { createSlice, createAsyncThunk } from '@reduxjs/toolkit'
import type { PayloadAction } from '@reduxjs/toolkit'
import axios from 'axios'
import type { Cell, CellOutput, Notebook, CellLanguage } from '../types/notebook'
import type { RootState } from './store'
import { fileHandleFor, notebookUrl, toIpynb } from '../lib/ipynb'

const API_BASE = '/api'

export type { CellLanguage, Cell, Notebook }

interface LibrarySuggestion {
  name: string
  version: string
  description: string
  reasoning: string
  installed_version?: string
  is_update: boolean
  category: 'data' | 'viz' | 'ml' | 'web' | 'utility'
  confidence: number
}

interface SuggestLibrariesResponse {
  suggestions: LibrarySuggestion[]
  detected_intent: string
  context_summary: string
}

interface NotebookState {
  /** Notebooks open in this window. The current one's copy here is only
   *  brought up to date when switching away from it. */
  notebooks: Notebook[]
  currentNotebookId: string | null
  currentNotebook: Notebook | null
  /** Each open notebook as last loaded or saved, to tell unsaved changes. */
  saved: Record<string, Notebook>
  /** Cells waiting for a result, by id. */
  running: string[]
  /** Notebooks stored in the server's notebooks folder. */
  library: { id: string; name: string }[]
  selectedCellIndex: number | null
  clipboardCell: Cell | null
  librarySuggestions: LibrarySuggestion[]
  suggestionsIntent: string
  suggestionsSummary: string
  suggestionsLoading: boolean
}

const initialState: NotebookState = {
  notebooks: [],
  currentNotebookId: null,
  currentNotebook: null,
  saved: {},
  running: [],
  library: [],
  selectedCellIndex: null,
  clipboardCell: null,
  librarySuggestions: [],
  suggestionsIntent: '',
  suggestionsSummary: '',
  suggestionsLoading: false,
}

// Async thunks
export const createNotebook = createAsyncThunk(
  'notebook/createNotebook',
  async (name: string) => {
    const res = await axios.post(`${API_BASE}/notebooks`, { name })
    return res.data
  }
)

export const deleteNotebook = createAsyncThunk(
  'notebook/deleteNotebook',
  async (id: string) => {
    await axios.delete(notebookUrl(id))
    return id
  }
)

export const setCurrentNotebook = createAsyncThunk(
  'notebook/setCurrentNotebook',
  async (id: string) => {
    const res = await axios.get<Notebook>(notebookUrl(id))
    return res.data
  }
)

export const fetchLibrary = createAsyncThunk('notebook/fetchLibrary', async () => {
  const res = await axios.get<{ notebooks: Notebook[] }>(`${API_BASE}/notebooks`)
  return res.data.notebooks.map(({ id, name }) => ({ id, name }))
})

export const executeCell = createAsyncThunk(
  'notebook/executeCell',
  async ({
    notebookId,
    cellId,
    code,
    language,
    sqlConnection,
  }: {
    notebookId: string
    cellId: string
    code: string
    language?: CellLanguage
    sqlConnection?: string
  }) => {
    const res = await axios.post(
      `${notebookUrl(notebookId)}/execute`,
      {
        cell_id: cellId,
        code,
        language: language || 'python', // Default to Python for backward compat
        sql_connection: sqlConnection, // For SQL cells
      },
      // A failed run (timeout, dead kernel) is a 4xx whose body says why.
      { validateStatus: () => true }
    )
    if (!Array.isArray(res.data?.outputs)) {
      throw new Error(res.data?.error ?? `The server could not run this cell (HTTP ${res.status})`)
    }
    return { cellId, ...(res.data as { execution_count: number; outputs: CellOutput[] }) }
  }
)

export const saveNotebook = createAsyncThunk(
  'notebook/saveNotebook',
  async (notebook: Notebook) => {
    const file = fileHandleFor(notebook.id)
    if (file) {
      const writable = await file.createWritable()
      await writable.write(JSON.stringify(toIpynb(notebook), null, 2))
      await writable.close()
    } else {
      await axios.put(notebookUrl(notebook.id), { notebook })
    }
    return notebook
  }
)

export const suggestLibraries = createAsyncThunk<SuggestLibrariesResponse | null, string, { state: RootState }>(
  'notebook/suggestLibraries',
  async (notebookId, { getState }) => {
    const state = getState()
    const notebook = state.notebook.currentNotebook
    if (!notebook) return null

    const notebookCode = notebook.cells
      .filter((c: Cell) => c.cell_type === 'code')
      .map((c: Cell) => (Array.isArray(c.source) ? c.source.join('') : c.source))
      .join('\n\n')

    const res = await axios.post<SuggestLibrariesResponse>(`${notebookUrl(notebookId)}/suggest-libraries`, {
      notebook_code: notebookCode,
      installed_packages: [],
      ignored_libraries: [],
    })
    return res.data
  }
)

export const ignoreLibrary = createAsyncThunk(
  'notebook/ignoreLibrary',
  async ({ notebookId, libraryName }: { notebookId: string; libraryName: string }) => {
    await axios.post(`${notebookUrl(notebookId)}/libraries/ignore`, {
      library_name: libraryName,
      reason: 'User ignored',
    })
    return libraryName
  }
)

/** Make `notebook` the current one, first putting the edits made to the
 * previous one back into the list so that switching never loses them. */
function show(state: NotebookState, notebook: Notebook | null) {
  const previous = state.currentNotebook
  if (previous) {
    const i = state.notebooks.findIndex((n) => n.id === previous.id)
    if (i >= 0) state.notebooks[i] = previous
  }
  if (state.currentNotebookId !== (notebook?.id ?? null)) state.selectedCellIndex = null
  state.currentNotebookId = notebook?.id ?? null
  state.currentNotebook = notebook
}

/** Open a notebook just loaded from storage, or switch to it if it is open. */
function open(state: NotebookState, notebook: Notebook) {
  if (state.currentNotebookId === notebook.id) return
  const existing = state.notebooks.find((n) => n.id === notebook.id)
  if (!existing) {
    state.notebooks.push(notebook)
    state.saved[notebook.id] = notebook
  }
  show(state, existing ?? notebook)
}

function remove(state: NotebookState, id: string) {
  if (state.currentNotebookId === id) show(state, null)
  state.notebooks = state.notebooks.filter((n) => n.id !== id)
  delete state.saved[id]
}

/** Drop one entry: a cell can be queued more than once. */
function finishRun(state: NotebookState, cellId: string) {
  const i = state.running.indexOf(cellId)
  if (i >= 0) state.running.splice(i, 1)
}

/** Put a run's result into its cell, even if another notebook is now shown. */
function setCellResult(
  state: NotebookState,
  notebookId: string,
  cellId: string,
  result: Partial<Pick<Cell, 'outputs' | 'execution_count'>>
) {
  const notebook =
    state.currentNotebookId === notebookId
      ? state.currentNotebook
      : state.notebooks.find((n) => n.id === notebookId)
  const cell = notebook?.cells.find((c) => c.id === cellId)
  if (cell) Object.assign(cell, result)
}

const notebookSlice = createSlice({
  name: 'notebook',
  initialState,
  reducers: {
    addCell: (state, action: PayloadAction<{ type: 'code' | 'markdown'; index?: number; language?: CellLanguage }>) => {
      if (!state.currentNotebook) return
      const newCell: Cell = {
        id: Math.random().toString(36),
        cell_type: action.payload.type,
        source: [],
        outputs: [],
        execution_count: null,
        metadata: {},
        ...(action.payload.language ? { language: action.payload.language } : {}),
      }
      const at = action.payload.index == null ? state.currentNotebook.cells.length : Math.max(0, Math.min(action.payload.index, state.currentNotebook.cells.length))
      state.currentNotebook.cells.splice(at, 0, newCell)
    },

    updateCell: (state, action: PayloadAction<{ index: number; updates: Partial<Cell> }>) => {
      if (!state.currentNotebook) return
      const cells = state.currentNotebook.cells
      if (cells[action.payload.index]) {
        cells[action.payload.index] = { ...cells[action.payload.index], ...action.payload.updates }
      }
    },

    deleteCell: (state, action: PayloadAction<number>) => {
      if (!state.currentNotebook) return
      state.currentNotebook.cells.splice(action.payload, 1)
      if (state.selectedCellIndex !== null) {
        state.selectedCellIndex = Math.min(state.selectedCellIndex, state.currentNotebook.cells.length - 1)
      }
    },

    setSelectedCell: (state, action: PayloadAction<number | null>) => {
      state.selectedCellIndex = action.payload
    },

    moveCell: (state, action: PayloadAction<{ index: number; dir: -1 | 1 }>) => {
      if (!state.currentNotebook) return
      const cells = state.currentNotebook.cells
      const j = action.payload.index + action.payload.dir
      if (action.payload.index >= 0 && action.payload.index < cells.length && j >= 0 && j < cells.length) {
        ;[cells[action.payload.index], cells[j]] = [cells[j], cells[action.payload.index]]
        state.selectedCellIndex = j
      }
    },

    reorderCell: (state, action: PayloadAction<{ fromIdx: number; toIdx: number }>) => {
      if (!state.currentNotebook || action.payload.fromIdx === action.payload.toIdx) return
      const cells = state.currentNotebook.cells
      const [cell] = cells.splice(action.payload.fromIdx, 1)
      cells.splice(action.payload.toIdx, 0, cell)
      state.selectedCellIndex = action.payload.toIdx
    },

    copyCell: (state, action: PayloadAction<number>) => {
      if (!state.currentNotebook || !state.currentNotebook.cells[action.payload]) return
      state.clipboardCell = JSON.parse(JSON.stringify(state.currentNotebook.cells[action.payload]))
    },

    cutCell: (state, action: PayloadAction<number>) => {
      if (!state.currentNotebook || !state.currentNotebook.cells[action.payload]) return
      state.clipboardCell = JSON.parse(JSON.stringify(state.currentNotebook.cells[action.payload]))
      state.currentNotebook.cells.splice(action.payload, 1)
    },

    pasteCell: (state, action: PayloadAction<number>) => {
      if (!state.currentNotebook || !state.clipboardCell) return
      const copy = {
        ...JSON.parse(JSON.stringify(state.clipboardCell)),
        id: Math.random().toString(36),
        outputs: [],
        execution_count: null,
      }
      const at = Math.max(0, Math.min(action.payload + 1, state.currentNotebook.cells.length))
      state.currentNotebook.cells.splice(at, 0, copy)
      state.selectedCellIndex = at
    },

    setSuggestionsLoading: (state, action: PayloadAction<boolean>) => {
      state.suggestionsLoading = action.payload
    },

    setSuggestions: (state, action: PayloadAction<{ suggestions: LibrarySuggestion[]; intent: string; summary: string }>) => {
      state.librarySuggestions = action.payload.suggestions
      state.suggestionsIntent = action.payload.intent
      state.suggestionsSummary = action.payload.summary
      state.suggestionsLoading = false
    },

    removeSuggestion: (state, action: PayloadAction<string>) => {
      state.librarySuggestions = state.librarySuggestions.filter((s) => s.name !== action.payload)
    },

    openNotebook: (state, action: PayloadAction<Notebook>) => open(state, action.payload),

    /** Take a notebook off the screen. Its file is not touched. */
    closeNotebook: (state, action: PayloadAction<string>) => remove(state, action.payload),

    renameNotebook: (state, action: PayloadAction<string>) => {
      if (state.currentNotebook) state.currentNotebook.name = action.payload
    },
  },

  extraReducers: (builder) => {
    builder
      .addCase(createNotebook.fulfilled, (state, action) => open(state, action.payload))
      .addCase(deleteNotebook.fulfilled, (state, action) => {
        remove(state, action.payload)
        state.library = state.library.filter((n) => n.id !== action.payload)
      })
      .addCase(setCurrentNotebook.fulfilled, (state, action) => open(state, action.payload))
      .addCase(fetchLibrary.fulfilled, (state, action) => {
        state.library = action.payload
      })
      .addCase(saveNotebook.fulfilled, (state, action) => {
        if (state.saved[action.payload.id]) state.saved[action.payload.id] = action.payload
      })
      .addCase(executeCell.pending, (state, action) => {
        state.running.push(action.meta.arg.cellId)
      })
      .addCase(executeCell.fulfilled, (state, action) => {
        finishRun(state, action.meta.arg.cellId)
        const { cellId, outputs, execution_count } = action.payload
        setCellResult(state, action.meta.arg.notebookId, cellId, { outputs, execution_count })
      })
      .addCase(executeCell.rejected, (state, action) => {
        finishRun(state, action.meta.arg.cellId)
        const { notebookId, cellId } = action.meta.arg
        const text = [action.error.message ?? 'The cell could not be run']
        setCellResult(state, notebookId, cellId, { outputs: [{ output_type: 'error', text }] })
      })
      .addCase(suggestLibraries.pending, (state) => {
        state.suggestionsLoading = true
      })
      .addCase(suggestLibraries.fulfilled, (state, action) => {
        if (action.payload) {
          state.librarySuggestions = action.payload.suggestions
          state.suggestionsIntent = action.payload.detected_intent
          state.suggestionsSummary = action.payload.context_summary
        }
        state.suggestionsLoading = false
      })
      .addCase(suggestLibraries.rejected, (state) => {
        state.suggestionsLoading = false
      })
      .addCase(ignoreLibrary.fulfilled, (state, action) => {
        state.librarySuggestions = state.librarySuggestions.filter((s) => s.name !== action.payload)
      })
  },
})

export const {
  addCell,
  updateCell,
  deleteCell,
  setSelectedCell,
  moveCell,
  reorderCell,
  copyCell,
  cutCell,
  pasteCell,
  setSuggestionsLoading,
  setSuggestions,
  removeSuggestion,
  openNotebook,
  closeNotebook,
  renameNotebook,
} = notebookSlice.actions

export default notebookSlice.reducer
