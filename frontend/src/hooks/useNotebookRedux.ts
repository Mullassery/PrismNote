import { useCallback } from 'react'
import { useDispatch, useSelector } from 'react-redux'
import type { AppDispatch } from '../store/store'
import type { Cell, CellLanguage } from '../types/notebook'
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

  const executeCell = useCallback(
    async (index: number, language?: CellLanguage, sqlConnection?: string) => {
      if (!currentNotebook) return
      const cell = currentNotebook.cells[index]
      if (!cell) return
      const code = Array.isArray(cell.source) ? cell.source.join('') : cell.source
      dispatch(
        executeCellAction({
          notebookId: currentNotebook.id,
          cellId: cell.id,
          code,
          language,
          sqlConnection,
        })
      )
    },
    [dispatch, currentNotebook]
  )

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
    addCell: (type: 'code' | 'markdown', index?: number) => dispatch(addCell({ type, index })),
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
