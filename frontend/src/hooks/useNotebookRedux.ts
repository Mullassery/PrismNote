import { cellSourceText } from '../types/notebook'
import { useCallback } from 'react'
import { useDispatch, useSelector } from 'react-redux'
import type { AppDispatch } from '../store/store'
import type { Cell, CellLanguage } from '../types/notebook'
import { autoSaveOn, defaultCellLanguage } from '../lib/preferences'
import { store } from '../store/store'
import { apiErrorMessage } from '../lib/errors'
import {
  hasUnsavedChanges,
  selectLibrary,
  selectNotebooks,
  selectCurrentNotebookId,
  selectCurrentNotebook,
  selectSelectedCellIndex,
  selectClipboardCell,
  selectLibrarySuggestions,
  selectSuggestionsIntent,
  selectSuggestionsSummary,
  selectSuggestionsLoading,
} from '../store/notebookSelectors'
import {
  addCell,
  updateCell,
  deleteCell,
  setSelectedCell,
  moveCell,
  reorderCell,
  copyCell,
  cutCell,
  pasteCell,
  closeNotebook,
  fetchLibrary,
  openNotebook,
  createNotebook as createNotebookAction,
  deleteNotebook as deleteNotebookAction,
  setCurrentNotebook as setCurrentNotebookAction,
  executeCell as executeCellAction,
  saveNotebook as saveNotebookAction,
  suggestLibraries as suggestLibrariesAction,
  ignoreLibrary as ignoreLibraryAction,
} from '../store/notebookSlice'

// Export getState and dispatch for use outside React components
export const getNotebookState = () => store.getState().notebook
export const getReduxDispatch = () => store.dispatch

/** Save the current notebook to where it was opened from. Reads the live
 * store, so it is safe to call from handlers holding an old render. Resolves
 * to whether it was saved; a failure is shown to the user. */
export async function saveCurrentNotebook(): Promise<boolean> {
  const notebook = getNotebookState().currentNotebook
  if (!notebook) return false
  try {
    await store.dispatch(saveNotebookAction(notebook)).unwrap()
    return true
  } catch (e) {
    alert(`"${notebook.name}" was NOT saved.\n\n${apiErrorMessage(e, 'Could not reach the server')}`)
    return false
  }
}

/** Save open notebooks a moment after each change, if turned on in Settings.
 * A failure is not shown: the notebook stays marked as unsaved, and the next
 * change tries again. Returns a function that stops it. */
export function startAutoSave(delay = 2000): () => void {
  // One per notebook, so that switching away does not cancel a save.
  const timers = new Map<string, ReturnType<typeof setTimeout>>()
  let last = getNotebookState().currentNotebook
  const stop = store.subscribe(() => {
    const now = getNotebookState().currentNotebook
    if (now === last) return
    last = now
    if (!now || !autoSaveOn() || !hasUnsavedChanges(store.getState(), now.id)) return
    const { id } = now
    clearTimeout(timers.get(id))
    timers.set(
      id,
      setTimeout(() => {
        timers.delete(id)
        const { currentNotebook, notebooks } = getNotebookState()
        const latest = currentNotebook?.id === id ? currentNotebook : notebooks.find((n) => n.id === id)
        if (latest && hasUnsavedChanges(store.getState(), id)) void store.dispatch(saveNotebookAction(latest))
      }, delay)
    )
  })
  return () => {
    timers.forEach(clearTimeout)
    stop()
  }
}

/** Run one cell of the current notebook. Resolves to whether it succeeded.
 * Reads the live store, so it is safe to call from any handler. */
export async function runCell(index: number): Promise<boolean> {
  const notebook = getNotebookState().currentNotebook
  const cell = notebook?.cells[index]
  if (!notebook || cell?.cell_type !== 'code') return true
  const result = await store.dispatch(
    executeCellAction({
      notebookId: notebook.id,
      cellId: cell.id,
      code: cellSourceText(cell.source),
      language: cell.language,
      sqlConnection: cell.sqlConnection,
    })
  )
  return executeCellAction.fulfilled.match(result) && !result.payload.outputs.some((o) => o.output_type === 'error')
}

/** Run cells in order, stopping at the first that fails (or is stopped). */
export async function runCells(from = 0, to = getNotebookState().currentNotebook?.cells.length ?? 0) {
  const id = getNotebookState().currentNotebookId
  for (let i = from; i < to; i++) {
    if (getNotebookState().currentNotebookId !== id || !(await runCell(i))) return
  }
}

/** Close a notebook without touching its file, asking first if that would
 * lose changes. */
export function closeOpenNotebook(id: string) {
  if (hasUnsavedChanges(store.getState(), id) && !confirm('Close without saving? Your changes will be lost.')) return
  store.dispatch(closeNotebook(id))
}

export function useNotebookStore() {
  const dispatch = useDispatch<AppDispatch>()

  // Selectors
  const notebooks = useSelector(selectNotebooks)
  const library = useSelector(selectLibrary)
  const currentNotebookId = useSelector(selectCurrentNotebookId)
  const currentNotebook = useSelector(selectCurrentNotebook)
  const selectedCellIndex = useSelector(selectSelectedCellIndex)
  const clipboardCell = useSelector(selectClipboardCell)
  const librarySuggestions = useSelector(selectLibrarySuggestions)
  const suggestionsIntent = useSelector(selectSuggestionsIntent)
  const suggestionsSummary = useSelector(selectSuggestionsSummary)
  const suggestionsLoading = useSelector(selectSuggestionsLoading)

  // Actions
  const createNotebook = useCallback(
    async (name: string) => {
      try {
        await dispatch(createNotebookAction(name)).unwrap()
      } catch (e) {
        alert(`Could not create a notebook: ${apiErrorMessage(e, 'unknown error')}`)
      }
    },
    [dispatch]
  )

  const deleteNotebook = useCallback(
    async (id: string) => {
      dispatch(deleteNotebookAction(id))
    },
    [dispatch]
  )

  const setCurrentNotebook = useCallback(
    async (id: string) => {
      // Already open: switch to it, keeping any unsaved changes.
      const open = getNotebookState().notebooks.find((n) => n.id === id)
      if (open) {
        dispatch(openNotebook(open))
        return
      }
      try {
        await dispatch(setCurrentNotebookAction(id)).unwrap()
      } catch (e) {
        alert(`Could not open this notebook: ${apiErrorMessage(e, 'unknown error')}`)
      }
    },
    [dispatch]
  )

  const executeCell = useCallback((index: number) => runCell(index), [])

  const refreshLibrary = useCallback(() => {
    dispatch(fetchLibrary())
  }, [dispatch])

  const suggestLibraries = useCallback(async () => {
    if (!currentNotebookId) return
    dispatch(suggestLibrariesAction(currentNotebookId))
  }, [dispatch, currentNotebookId])

  const ignoreLibrary = useCallback(
    async (libraryName: string) => {
      if (!currentNotebookId) return
      dispatch(ignoreLibraryAction({ notebookId: currentNotebookId, libraryName }))
    },
    [dispatch, currentNotebookId]
  )

  return {
    // State
    notebooks,
    library,
    currentNotebookId,
    currentNotebook,
    selectedCellIndex,
    clipboardCell,
    librarySuggestions,
    suggestionsIntent,
    suggestionsSummary,
    suggestionsLoading,
    // Actions
    createNotebook,
    deleteNotebook,
    setCurrentNotebook,
    addCell: (type: 'code' | 'markdown', index?: number, language?: CellLanguage) =>
      dispatch(addCell({ type, index, language: type === 'code' ? (language ?? defaultCellLanguage()) : undefined })),
    updateCell: (index: number, updates: Partial<Cell>) => dispatch(updateCell({ index, updates })),
    deleteCell: (index: number) => dispatch(deleteCell(index)),
    setSelectedCell: (index: number | null) => dispatch(setSelectedCell(index)),
    moveCell: (index: number, dir: -1 | 1) => dispatch(moveCell({ index, dir })),
    reorderCell: (fromIdx: number, toIdx: number) => dispatch(reorderCell({ fromIdx, toIdx })),
    copyCell: (index: number) => dispatch(copyCell(index)),
    cutCell: (index: number) => dispatch(cutCell(index)),
    pasteCell: (afterIndex: number) => dispatch(pasteCell(afterIndex)),
    executeCell,
    saveNotebook: saveCurrentNotebook,
    closeNotebook: closeOpenNotebook,
    refreshLibrary,
    suggestLibraries,
    ignoreLibrary,
    // Store methods for compatibility
    getState: () => store.getState().notebook,
  }
}
