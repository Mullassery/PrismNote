import { useEffect, useState } from 'react'
import './App.css'
import './styles/animations.css'
import './styles/components.css'
import {
  Files,
  TerminalSquare,
  Settings as SettingsIcon,
  CircleUserRound,
  Plus,
  BookOpen,
  FolderOpen,
  FileUp,
  Save,
  Palette,
  Play,
  PanelLeft,
  PanelBottom,
  Rocket,
} from 'lucide-react'
import { Briefcase, GitBranch, Database, Table2, Library, BarChart3, Network, GitGraph, Sparkles } from 'lucide-react'
import Notebook from './components/Notebook'
import SchemaExplorer from './components/SchemaExplorer'
import TableMetadataPanel from './components/TableMetadataPanel'
import RelationshipMap from './components/RelationshipMap'
import { toDbType, type DbType } from './lib/schemaParser'
import DataExplorer, { ExplorerPicker, type ExplorerTarget } from './components/DataExplorer'
import DataCatalogPanel from './components/DataCatalogPanel'
import AIAssistant from './components/AIAssistant'
import { useViz } from './hooks/useViz'
import { getAiConfig } from './api/ai'
import { isDataFile, useExplorerRequest } from './hooks/useExplorerRequest'
import JobsPanel from './components/JobsPanel'
import GitPanel from './components/GitPanel'
import DeployPanel from './components/DeployPanel'
import DataPanel from './components/DataPanel'
import FileExplorer from './components/FileExplorer'
import BottomPanel, { type BottomPanelTab } from './components/BottomPanel'
import PlotsPanel from './components/PlotsPanel'
import MenuBar from './components/MenuBar'
import UnifiedSearch, { type SearchResult } from './components/UnifiedSearch'
import ConnectionChooser from './components/ConnectionChooser'
import CommandPalette, { type Command } from './components/CommandPalette'
import SettingsModal from './components/SettingsModal'
import KeyboardShortcutsModal from './components/KeyboardShortcutsModal'
import { useNotebookStore, getNotebookState, runCells, saveCurrentNotebook, startAutoSave } from './hooks/useNotebookRedux'
import { useWorkspace, openNotebookFile, openServerNotebook } from './hooks/useWorkspace'
import { useAuth } from './hooks/useAuth'
import { isInEditor, isTyping } from './lib/keyboard'
import { apiErrorMessage } from './lib/errors'
import { usePythonVersion } from './hooks/usePythonVersion'
import { selectCurrentRunning } from './store/notebookSelectors'
import { useSelector } from 'react-redux'
import { cellSourceLines, cellSourceText, errorFromOutputs } from './types/notebook'
import type { LucideIcon } from 'lucide-react'

function App() {
  const auth = useAuth()
  const [theme, setTheme] = useState<'light' | 'dark'>('dark')
  const [panels, setPanels] = useState({ files: true, terminal: true, notebook: true })
  const [searchOpen, setSearchOpen] = useState(false)
  const [jobsOpen, setJobsOpen] = useState(false)
  const [gitOpen, setGitOpen] = useState(false)
  const [gitFocus, setGitFocus] = useState<'commit' | 'clone' | undefined>(undefined)
  const [jobsCreate, setJobsCreate] = useState(false)
  const [deployOpen, setDeployOpen] = useState(false)
  const [dataOpen, setDataOpen] = useState(false)
  const [plotsOpen, setPlotsOpen] = useState(false)
  const [catalogOpen, setCatalogOpen] = useState(false)
  const [catalogEntry, setCatalogEntry] = useState<string | null>(null)
  const [lineageTable, setLineageTable] = useState<string | null>(null)
  const [aiOpen, setAiOpen] = useState(false)
  const [explorer, setExplorer] = useState<{ target: ExplorerTarget; title: string } | null>(null)
  const [explorerPicker, setExplorerPicker] = useState(false)
  const [railMenu, setRailMenu] = useState<null | 'settings' | 'accounts'>(null)
  const [overlay, setOverlay] = useState<null | 'command' | 'settings' | 'theme'>(null)
  const [shortcutsOpen, setShortcutsOpen] = useState(false)
  // BottomPanel state — lifted from component so it persists when panel is toggled off/on
  const [bottomTab, setBottomTab] = useState<BottomPanelTab>('output')
  const [bottomHeight, setBottomHeight] = useState(240)
  const [terminalHistory, setTerminalHistory] = useState<{ cmd: string; out: string }[]>([
    { cmd: '', out: 'PrismNote terminal — type a command. (python, ls, pip …)' },
  ])
  // Schema explorer state
  const [leftPanel, setLeftPanel] = useState<'files' | 'schema'>('files')
  const [tableMetaOpen, setTableMetaOpen] = useState(false)
  const [selectedTableMeta, setSelectedTableMeta] = useState<{
    connId: string
    tableName: string
    schemaName: string
    dbType: DbType
  } | null>(null)
  const [relationshipMapOpen, setRelationshipMapOpen] = useState(false)
  // Database for the map when no table was selected.
  const [mapConnection, setMapConnection] = useState<{ connId: string; schemaName?: string; dbType: DbType } | null>(null)
  const { currentNotebookId, currentNotebook, createNotebook, addCell, updateCell, library, refreshLibrary, setCurrentNotebook, selectedCellIndex, setSelectedCell } = useNotebookStore()
  const openFolder = useWorkspace((s) => s.openFolder)

  const python = usePythonVersion()
  const running = useSelector(selectCurrentRunning)

  useEffect(() => startAutoSave(), [])
  // Also tells autocomplete where Ollama is.
  useEffect(() => { getAiConfig().catch(() => {}) }, [])

  useEffect(() => {
    const close = () => setRailMenu(null)
    window.addEventListener('click', close)
    return () => window.removeEventListener('click', close)
  }, [])

  // The start screen lists the saved notebooks; keep it current.
  useEffect(() => {
    if (!currentNotebookId) refreshLibrary()
  }, [currentNotebookId, refreshLibrary])

  // Warn user before closing if a notebook is open
  useEffect(() => {
    const handler = (e: BeforeUnloadEvent) => {
      if (currentNotebookId) {
        e.preventDefault()
        e.returnValue = ''
      }
    }
    window.addEventListener('beforeunload', handler)
    return () => window.removeEventListener('beforeunload', handler)
  }, [currentNotebookId])

  useEffect(() => {
    const saved = (localStorage.getItem('pn-theme') as 'light' | 'dark') || 'dark'
    setTheme(saved)
    document.documentElement.classList.toggle('dark', saved === 'dark')
    const fs = localStorage.getItem('pn-code-size')
    if (fs) document.documentElement.style.setProperty('--pn-code-size', `${fs}px`)
  }, [])

  // Responsive layout: stagger panel collapse at three independent breakpoints
  // - 1400px: hide AI panel first (keep files)
  // - 900px: hide files panel (keep center)
  // - 700px: hide terminal (keep essential UI)
  useEffect(() => {
    const HIDE_FILES = 900 // hide files panel
    const TIGHT = 700 // hide terminal
    let prev = {
      hideFiles: window.innerWidth < HIDE_FILES,
      tight: window.innerWidth < TIGHT,
    }
    if (prev.hideFiles || prev.tight) {
      setPanels((p) => ({
        files: prev.hideFiles ? false : p.files,
        terminal: prev.tight ? false : p.terminal,
        notebook: p.notebook,
      }))
    }
    const onResize = () => {
      const hideFiles = window.innerWidth < HIDE_FILES
      const tight = window.innerWidth < TIGHT
      if (hideFiles !== prev.hideFiles || tight !== prev.tight) {
        prev = { hideFiles, tight }
        setPanels((p) => ({ files: !hideFiles, terminal: !tight, notebook: p.notebook }))
      }
    }
    window.addEventListener('resize', onResize)
    return () => window.removeEventListener('resize', onResize)
  }, [])

  // global shortcuts: ⇧⌘P palette · ⌘K search · ⌘⇧⏎ run all · ⌘, settings
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey
      if (mod && e.shiftKey && e.key.toLowerCase() === 'p') {
        e.preventDefault()
        setOverlay('command')
      } else if (mod && !e.shiftKey && e.key.toLowerCase() === 'i') {
        // ⌘I toggles AI Assistant
        e.preventDefault()
        setAiOpen(prev => !prev)
      } else if (mod && !e.shiftKey && e.key.toLowerCase() === 'k' && !isInEditor(e.target)) {
        // ⌘K opens global search (Monaco intercepts it for in-cell AI when an
        // editor is focused, so this fires only outside a cell).
        e.preventDefault()
        setSearchOpen(true)
      } else if (mod && e.shiftKey && e.key === 'Enter') {
        e.preventDefault()
        e.stopPropagation() // the editor would insert a line
        runCells()
      } else if (mod && e.key === ',') {
        e.preventDefault()
        setOverlay('settings')
      } else if (mod && e.key.toLowerCase() === 'e') {
        // ⌘E — Data Explorer (the headline feature)
        e.preventDefault()
        closeCenterOverlays()
        setExplorerPicker(true)
      } else if (mod && e.key.toLowerCase() === 'n') {
        e.preventDefault()
        newNotebook()
      } else if (mod && e.key.toLowerCase() === 'o') {
        e.preventDefault()
        openNotebookFile()
      } else if (mod && e.key.toLowerCase() === 's') {
        e.preventDefault()
        saveCurrentNotebook()
      } else if (e.key === '?' && !isTyping(e.target)) {
        e.preventDefault()
        setShortcutsOpen(true)
      }
    }
    // Before the cell editor, which has its own use for ⌘⇧⏎.
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [])

  const applyTheme = (t: 'light' | 'dark') => {
    setTheme(t)
    document.documentElement.classList.toggle('dark', t === 'dark')
    localStorage.setItem('pn-theme', t)
  }
  const toggleTheme = () => applyTheme(theme === 'light' ? 'dark' : 'light')

  const togglePanel = (p: 'files' | 'terminal' | 'notebook') => setPanels((s) => ({ ...s, [p]: !s[p] }))

  const openTableMeta = (connId: string, tableName: string, schemaName: string, dbType: string) => {
    setMapConnection((map) => (map?.connId === connId ? map : null))
    setSelectedTableMeta({ connId, tableName, schemaName, dbType: toDbType(dbType) })
    setTableMetaOpen(true)
  }

  // The center column hosts several full-bleed overlays (Data Explorer, Data &
  // SQL, Jobs, Git, Deploy). They are mutually exclusive — opening one closes
  // the others so they never stack and "trap" a hidden panel underneath.
  const closeCenterOverlays = () => {
    setDataOpen(false); setJobsOpen(false); setGitOpen(false); setDeployOpen(false); setCatalogOpen(false)
    setExplorer(null); setExplorerPicker(false)
  }
  /** Toggle a boolean center overlay, closing any other that's open. */
  const toggleCenter = (isOpen: boolean, open: () => void) => {
    closeCenterOverlays()
    if (!isOpen) open()
  }

  /** Show a cell of the current notebook, once it is on the page. */
  const goToCell = (cellId: string) => {
    const index = getNotebookState().currentNotebook?.cells.findIndex((c) => c.id === cellId) ?? -1
    if (index < 0) return
    setSelectedCell(index)
    setTimeout(() => document.querySelector(`[data-cell-index="${index}"]`)?.scrollIntoView({ behavior: 'smooth', block: 'center' }), 50)
  }

  const openSearchResult = async ({ category, title, target }: SearchResult) => {
    closeCenterOverlays()
    if (target.catalog_id) {
      setCatalogEntry(target.catalog_id)
      setCatalogOpen(true)
    } else if (target.connection_id) {
      setDataOpen(true)
    } else if (target.path?.endsWith('.ipynb')) {
      await openServerNotebook(target.path, title).catch((e) => alert(`Could not open ${title}: ${apiErrorMessage(e, 'unknown error')}`))
    } else if (target.path && isDataFile(target.path)) {
      setExplorer({ target: { source: { kind: 'file', path: target.path } }, title })
    } else if (target.path) {
      alert(`PrismNote opens notebooks and data files. This one is at:\n${target.path}`)
    } else if (target.notebook_id) {
      setPanels((p) => ({ ...p, notebook: true }))
      await setCurrentNotebook(target.notebook_id)
      if (target.cell_id) goToCell(target.cell_id)
      if (category === 'variable') showBottomTab('variables')
    }
  }

  const showBottomTab = (tab: BottomPanelTab) => {
    setPanels((p) => ({ ...p, terminal: true }))
    setBottomTab(tab)
  }

  // The cell the AI Assistant works on: the one last clicked.
  const assistantIndex = selectedCellIndex ?? (currentNotebook?.cells.length === 1 ? 0 : -1)
  const assistantCell = currentNotebook?.cells[assistantIndex]

  const applyAiCode = (code: string, cellId?: string) => {
    const { currentNotebook: open } = getNotebookState()
    if (!open) return alert('Open a notebook first.')
    const source = cellSourceLines(code)
    if (cellId) {
      const index = open.cells.findIndex((c) => c.id === cellId)
      if (index < 0) return alert('That cell is not in the open notebook.')
      updateCell(index, { source })
    } else {
      const at = assistantCell ? assistantIndex + 1 : open.cells.length
      addCell('code', at, assistantCell?.language)
      updateCell(at, { source })
    }
  }

  // Data Explorer — the product's #1 surface. Opening with no target shows the
  // dataset chooser; otherwise it jumps straight into the grid.
  const openExplorer = () => {
    if (explorer || explorerPicker) { setExplorer(null); setExplorerPicker(false); return }
    closeCenterOverlays()
    setExplorerPicker(true)
  }
  const showExplorer = (target: ExplorerTarget, title: string) => {
    closeCenterOverlays()
    setExplorer({ target, title })
  }
  // From the explorer's "Visualize" button: drive the Visualization Pane's
  // Explore mode and make sure the bottom panel (which hosts it) is visible.
  const openVizFor = (target: ExplorerTarget, title: string) => {
    useViz.getState().requestExplore(target, title)
    setPanels((s) => ({ ...s, terminal: true }))
  }

  // Any panel can ask to open the Data Explorer (e.g. double-clicking a Parquet
  // file in the server file browser) — keeps the product feeling like one flow.
  const explorerReqNonce = useExplorerRequest((s) => s.nonce)
  useEffect(() => {
    if (explorerReqNonce > 0) {
      const { target, title } = useExplorerRequest.getState()
      if (target) { closeCenterOverlays(); setExplorer({ target, title }) }
    }
  }, [explorerReqNonce])

  // Auto-open plots panel when visualization is created
  const vizNonce = useViz((s) => s.nonce)
  useEffect(() => {
    if (vizNonce > 0) {
      setPlotsOpen(true)
    }
  }, [vizNonce])

  // Create instantly with a unique default name (rename later). Avoids
  // window.prompt, which is silently suppressed in embedded browsers, PWAs,
  // and after Chrome's "prevent additional dialogs" — a common reason the
  // button appeared to do nothing.
  const newNotebook = () => {
    let name = 'Untitled'
    const { notebooks, library } = getNotebookState()
    for (let i = 1; [...notebooks, ...library].some((n) => n.name === name); i++) name = `Untitled ${i}`
    createNotebook(name)
  }

  const relationshipMap = mapConnection ?? selectedTableMeta

  // ── Command Palette command set ──
  const commands: Command[] = [
    { id: 'data-explorer', category: 'Explore', title: 'Open Data Explorer', shortcut: '⌘E', icon: <Table2 size={14} />, keywords: 'dataframe table grid columns schema statistics parquet csv iceberg duckdb', run: () => { closeCenterOverlays(); setExplorerPicker(true) } },
    { id: 'data-catalog', category: 'Explore', title: 'Data Catalog', icon: <Library size={14} />, keywords: 'catalog governance pii metadata lineage tables columns', run: () => { closeCenterOverlays(); setCatalogOpen(true) } },
    { id: 'new-nb', category: 'File', title: 'New Notebook', shortcut: '⌘N', icon: <Plus size={14} />, run: newNotebook },
    { id: 'open-folder', category: 'File', title: 'Open Folder…', icon: <FolderOpen size={14} />, run: openFolder },
    { id: 'open-file', category: 'File', title: 'Open File…', shortcut: '⌘O', icon: <FileUp size={14} />, keywords: 'notebook ipynb', run: openNotebookFile },
    { id: 'save', category: 'File', title: 'Save Notebook', shortcut: '⌘S', icon: <Save size={14} />, run: saveCurrentNotebook },
    { id: 'add-cell', category: 'Edit', title: 'Add Code Cell', icon: <Plus size={14} />, run: () => addCell('code') },
    { id: 'run-all', category: 'Run', title: 'Run All Cells', shortcut: '⌘⇧⏎', icon: <Play size={14} />, run: () => runCells() },
    { id: 'jobs', category: 'Run', title: 'Jobs…', icon: <Briefcase size={14} />, keywords: 'schedule cron airflow', run: () => { closeCenterOverlays(); setJobsOpen(true) } },
    { id: 'git', category: 'Run', title: 'Source Control…', icon: <GitBranch size={14} />, keywords: 'git github commit push pull clone', run: () => { closeCenterOverlays(); setGitOpen(true) } },
    { id: 'deploy', category: 'Run', title: 'Deploy to Cloud…', icon: <Rocket size={14} />, keywords: 'docker kubernetes k8s fly deploy cloud', run: () => { closeCenterOverlays(); setDeployOpen(true) } },
    { id: 'data', category: 'Run', title: 'Data Querying…', icon: <Database size={14} />, keywords: 'database sql query warehouse connection', run: () => { closeCenterOverlays(); setDataOpen(true) } },
    { id: 'toggle-files', category: 'View', title: 'Toggle File Explorer', icon: <PanelLeft size={14} />, run: () => togglePanel('files') },
    { id: 'toggle-term', category: 'View', title: 'Toggle Terminal', icon: <PanelBottom size={14} />, run: () => togglePanel('terminal') },
    { id: 'theme-dark', category: 'Preferences', title: 'Color Theme: Dark', icon: <Palette size={14} />, keywords: 'color palette appearance', run: () => applyTheme('dark') },
    { id: 'theme-light', category: 'Preferences', title: 'Color Theme: Light', icon: <Palette size={14} />, keywords: 'color palette appearance', run: () => applyTheme('light') },
    { id: 'settings', category: 'Preferences', title: 'Open Settings', shortcut: '⌘,', icon: <SettingsIcon size={14} />, run: () => setOverlay('settings') },
  ]

  const themeCommands: Command[] = [
    { id: 't-dark', title: 'Dark (Claude warm)', category: 'Color Theme', run: () => applyTheme('dark') },
    { id: 't-light', title: 'Light', category: 'Color Theme', run: () => applyTheme('light') },
  ]

  const railBtn = (active: boolean, onClick: () => void, title: string, Icon: LucideIcon, stop = false) => (
    <button
      aria-pressed={active}
      aria-label={title.split('  ')[0]}
      onClick={(e) => {
        if (stop) e.stopPropagation()
        onClick()
      }}
      title={title}
      className={`relative w-12 h-12 flex items-center justify-center transition-colors rounded ${
        active ? 'pn-text bg-blue-500/10' : 'pn-faint hover:pn-text'
      }`}
    >
      {active && <span className="absolute left-0 top-2 bottom-2 w-[3px] rounded-r prism-bar shadow-[0_0_10px_rgba(167,139,250,0.7)]" />}
      <Icon size={20} />
    </button>
  )

  return (
    <div className="h-screen w-screen flex flex-col pn-app overflow-hidden">
      <MenuBar
        theme={theme}
        onToggleTheme={toggleTheme}
        panels={panels}
        onTogglePanel={togglePanel}
        onOpenSearch={() => setSearchOpen(true)}
        onOpenJobs={(create) => { closeCenterOverlays(); setJobsCreate(!!create); setJobsOpen(true) }}
        onOpenGit={(focus) => { closeCenterOverlays(); setGitFocus(focus); setGitOpen(true) }}
        onOpenCommandPalette={() => setOverlay('command')}
        onOpenDataExplorer={() => { closeCenterOverlays(); setExplorerPicker(true) }}
        onOpenData={() => { closeCenterOverlays(); setDataOpen(true) }}
      />

      <div className="flex-1 flex overflow-hidden">
        {/* Activity rail */}
        <div className="w-12 shrink-0 pn-bar border-r pn-bd flex flex-col items-center py-1">
          {/* Data surfaces — the product's focus */}
          {railBtn(!!explorer || explorerPicker, openExplorer, 'Data Explorer  ⌘E', Table2)}
          {railBtn(dataOpen, () => toggleCenter(dataOpen, () => setDataOpen(true)), 'Data Querying', Database)}
          {railBtn(aiOpen, () => setAiOpen(!aiOpen), 'AI Assistant', Sparkles)}
          {railBtn(plotsOpen, () => setPlotsOpen(!plotsOpen), 'Plots & Dashboards', BarChart3)}
          {railBtn(relationshipMapOpen, () => setRelationshipMapOpen(!relationshipMapOpen), 'Relationship Map', GitGraph)}
          <div className="w-7 my-1 border-t pn-bd" />
          {/* Workspace */}
          {railBtn(panels.notebook, () => togglePanel('notebook'), 'Data Science Notebook', BookOpen)}
          {railBtn(panels.files && leftPanel === 'files', () => { setPanels(p => ({...p, files: true})); setLeftPanel('files') }, 'Files', Files)}
          {railBtn(panels.files && leftPanel === 'schema', () => { setPanels(p => ({...p, files: true})); setLeftPanel('schema') }, 'Schema Browser', Network)}
          {railBtn(panels.terminal, () => togglePanel('terminal'), 'Terminal Console', TerminalSquare)}
          <div className="w-7 my-1 border-t pn-bd" />
          {/* Operations */}
          {railBtn(gitOpen, () => toggleCenter(gitOpen, () => setGitOpen(true)), 'Source Control', GitBranch)}
          {railBtn(jobsOpen, () => toggleCenter(jobsOpen, () => setJobsOpen(true)), 'Jobs', Briefcase)}
          <div className="flex-1" />
          {railBtn(railMenu === 'accounts', () => setRailMenu(railMenu === 'accounts' ? null : 'accounts'), 'Accounts', CircleUserRound, true)}
          {railBtn(railMenu === 'settings', () => setRailMenu(railMenu === 'settings' ? null : 'settings'), 'Settings', SettingsIcon, true)}
        </div>

        {/* Activity rail popups (Settings gear / Accounts) */}
        {railMenu && (
          <div
            className="fixed left-12 bottom-7 z-50 min-w-[230px] pn-solid-bg border pn-bd pn-text rounded-lg shadow-2xl shadow-black/50 py-1 text-[13px]"
            onClick={(e) => e.stopPropagation()}
          >
            {railMenu === 'settings'
              ? [
                  { label: 'Command Palette…', shortcut: '⇧⌘P', action: () => setOverlay('command') },
                  { label: 'Settings', shortcut: '⌘,', action: () => setOverlay('settings') },
                  { label: 'Color Theme…', action: () => setOverlay('theme'), sep: true },
                  { label: 'About PrismNote', action: () => alert('PrismNote — a modern data-science notebook.\nRust engine · React UI.') },
                ].map((it: { label: string; shortcut?: string; action: () => void; sep?: boolean }, i) => (
                  <div key={i}>
                    <button
                      onClick={() => { it.action?.(); setRailMenu(null) }}
                      className="w-full flex items-center justify-between px-3 py-1.5 rounded-md hover:bg-blue-600 hover:text-white"
                    >
                      <span>{it.label}</span>
                      {it.shortcut && <span className="text-xs pn-faint ml-6">{it.shortcut}</span>}
                    </button>
                    {it.sep && <div className="my-1 border-t pn-bd" />}
                  </div>
                ))
              : (
                <>
                  {auth.user && !auth.user.local && (
                    <>
                      <div className="px-3 py-2 flex items-center gap-2 border-b pn-bd">
                        <div className="w-8 h-8 rounded-full prism-bg flex items-center justify-center text-white text-sm font-semibold">
                          {auth.user.email.charAt(0).toUpperCase()}
                        </div>
                        <div className="leading-tight">
                          <div className="pn-text text-[13px] font-medium">{auth.user.email}</div>
                          <div className="pn-faint text-[11px]">{auth.user.roles.join(', ')}</div>
                        </div>
                      </div>
                      <div className="px-3 py-1">
                        <button
                          onClick={() => { auth.logout(); setRailMenu(null) }}
                          className="w-full text-left px-3 py-1.5 rounded-md text-rose-400 hover:bg-rose-600/20 transition-colors text-sm"
                        >
                          Sign out
                        </button>
                      </div>
                      <div className="my-1 border-t pn-bd" />
                    </>
                  )}
                  <button onClick={() => { setOverlay('settings'); setRailMenu(null) }} className="w-full text-left px-3 py-1.5 rounded-md hover:bg-blue-600 hover:text-white">
                    Open Settings…
                  </button>
                  <button onClick={() => { window.open('https://github.com/Mullassery/PrismNote#readme', '_blank'); setRailMenu(null) }} className="w-full text-left px-3 py-1.5 rounded-md hover:bg-blue-600 hover:text-white">
                    Documentation
                  </button>
                </>
              )}
          </div>
        )}

        {/* Left: file explorer or schema browser */}
        {panels.files && (leftPanel === 'schema' ? <SchemaExplorer onSelectTable={openTableMeta} /> : <FileExplorer />)}

        {/* Center: code panel + bottom panel */}
        <div className="flex-1 flex flex-col overflow-hidden min-w-0">
          {/* Notebook area with overlays - only covers notebook space, not terminal */}
          <div className={`overflow-hidden relative ${panels.notebook || explorer || explorerPicker || dataOpen || jobsOpen || gitOpen || deployOpen || catalogOpen ? 'flex-1' : ''}`}>
            {jobsOpen && <JobsPanel onClose={() => setJobsOpen(false)} initialCreate={jobsCreate} />}
            {gitOpen && <GitPanel onClose={() => setGitOpen(false)} initialFocus={gitFocus} />}
            {deployOpen && <DeployPanel onClose={() => setDeployOpen(false)} />}
            {dataOpen && <DataPanel onClose={() => setDataOpen(false)} />}
            {catalogOpen && (
              <div className="absolute inset-0 z-20">
                <DataCatalogPanel
                  notebookId={currentNotebook?.id}
                  selected={catalogEntry}
                  onClose={() => setCatalogOpen(false)}
                  onViewLineage={async (entry) => {
                    setCatalogOpen(false)
                    await setCurrentNotebook(entry.notebook_id!)
                    setLineageTable(entry.table_name)
                    showBottomTab('lineage')
                  }}
                />
              </div>
            )}
            {explorerPicker && (
              <ExplorerPicker
                onClose={() => setExplorerPicker(false)}
                onPick={(target, title) => { setExplorer({ target, title }); setExplorerPicker(false) }}
              />
            )}
            {explorer && (
              <DataExplorer
                target={explorer.target}
                title={explorer.title}
                onClose={() => setExplorer(null)}
                onVisualize={openVizFor}
              />
            )}
            <div className={`overflow-hidden ${panels.notebook ? 'flex-1' : ''}`}>
            {panels.notebook && (currentNotebookId ? (
              <Notebook />
            ) : (
              <div className="h-full flex flex-col overflow-auto bg-gradient-to-b from-slate-900/30 to-slate-900/5">
                {/* Hero Section */}
                <div className="flex-1 flex items-center justify-center px-6 pt-20 pb-10">
                  <div className="max-w-3xl w-full">
                    {/* Logo & Title */}
                    <div className="text-center mb-12">
                      <div className="mx-auto mb-6 w-20 h-20 rounded-3xl prism-bg flex items-center justify-center shadow-[0_20px_60px_-12px_rgba(139,92,246,0.4)]">
                        <BookOpen size={40} className="text-white" />
                      </div>
                      <h1 className="text-5xl font-bold mb-4 tracking-tight">
                        <span className="prism-text">Prism</span><span className="pn-text">Note</span>
                      </h1>
                      <p className="text-xl pn-muted mb-2">Data science notebook. Fast. Open source. Works locally.</p>
                      <p className="text-sm pn-faint">No cloud. No accounts. No waiting.</p>
                    </div>

                    {/* CTA Buttons */}
                    <div className="flex flex-col sm:flex-row gap-3 justify-center mb-14">
                      <button
                        onClick={() => { closeCenterOverlays(); setExplorerPicker(true) }}
                        className="flex items-center justify-center gap-2 px-7 py-3.5 rounded-xl prism-bg text-white font-semibold text-base hover:brightness-110 transition shadow-lg shadow-purple-500/20"
                      >
                        <Table2 size={20} /> Explore Data
                      </button>
                      <button
                        onClick={newNotebook}
                        className="flex items-center justify-center gap-2 px-7 py-3.5 rounded-xl bg-white/10 hover:bg-white/20 border pn-bd pn-text font-semibold text-base transition"
                      >
                        <Plus size={20} /> New Notebook
                      </button>
                    </div>

                    {/* Features Grid */}
                    <div className="grid grid-cols-3 gap-3 mb-12">
                      <div className="p-4 rounded-lg bg-white/5 border pn-bd/30 text-center">
                        <div className="text-2xl mb-2">📊</div>
                        <p className="text-xs font-medium pn-text mb-1">Explore</p>
                        <p className="text-[11px] pn-faint">Browse data files visually</p>
                      </div>
                      <div className="p-4 rounded-lg bg-white/5 border pn-bd/30 text-center">
                        <div className="text-2xl mb-2">📈</div>
                        <p className="text-xs font-medium pn-text mb-1">Visualize</p>
                        <p className="text-[11px] pn-faint">Build charts without code</p>
                      </div>
                      <div className="p-4 rounded-lg bg-white/5 border pn-bd/30 text-center">
                        <div className="text-2xl mb-2">🤖</div>
                        <p className="text-xs font-medium pn-text mb-1">AI</p>
                        <p className="text-[11px] pn-faint">Get help from Claude/Ollama</p>
                      </div>
                    </div>

                    {/* Quick Tips */}
                    <div className="space-y-2 text-center">
                      <p className="text-sm pn-faint flex items-center justify-center gap-2">
                        <kbd className="px-2 py-1 rounded bg-white/10 border pn-bd font-mono text-[12px]">⌘E</kbd>
                        <span>Open Data Explorer anytime</span>
                      </p>
                      <p className="text-sm pn-faint flex items-center justify-center gap-2">
                        <kbd className="px-2 py-1 rounded bg-white/10 border pn-bd font-mono text-[12px]">⌘N</kbd>
                        <span>Create new notebook</span>
                      </p>
                    </div>

                    {library.length > 0 && (
                      <div className="mt-10">
                        <h2 className="text-sm font-semibold pn-muted mb-2">Your notebooks</h2>
                        <div className="max-h-64 overflow-y-auto rounded-lg border pn-bd">
                          {library.map((n) => (
                            <button
                              key={n.id}
                              onClick={() => setCurrentNotebook(n.id)}
                              className="w-full flex items-center gap-2 px-3 py-2 text-left text-sm pn-text pn-hover"
                            >
                              <BookOpen size={14} className="pn-faint shrink-0" />
                              <span className="truncate">{n.name}</span>
                            </button>
                          ))}
                        </div>
                      </div>
                    )}
                  </div>
                </div>

                {/* Footer Info */}
                <div className="px-6 py-4 border-t pn-bd/30 bg-white/2">
                  <div className="max-w-3xl mx-auto flex items-center justify-between text-xs pn-faint">
                    <div>
                      <p>✨ <span className="pn-text font-medium">No setup required.</span> Everything works locally.</p>
                    </div>
                    <a href="https://github.com/Mullassery/PrismNote" target="_blank" rel="noreferrer" className="text-blue-400 hover:text-blue-300 font-medium">
                      GitHub →
                    </a>
                  </div>
                </div>
              </div>
            ))}
            </div>
          </div>
          {panels.terminal && (
            <BottomPanel
              notebookVisible={panels.notebook}
              onClose={() => togglePanel('terminal')}
              onOpenExplorer={(target, title) => showExplorer(target, title)}
              tab={bottomTab}
              onTabChange={setBottomTab}
              height={bottomHeight}
              onHeightChange={setBottomHeight}
              terminalHistory={terminalHistory}
              onTerminalHistoryChange={setTerminalHistory}
              lineageTable={lineageTable}
            />
          )}
        </div>

        {/* Right: AI Assistant */}
        {aiOpen && (
          <div className="w-96 shrink-0 border-l pn-bd overflow-hidden">
            <AIAssistant
              cell={assistantCell && {
                id: assistantCell.id,
                number: assistantIndex + 1,
                code: cellSourceText(assistantCell.source),
                language: assistantCell.cell_type === 'markdown' ? 'markdown' : (assistantCell.language ?? 'python'),
                error: errorFromOutputs(assistantCell.outputs) ?? undefined,
              }}
              onApply={applyAiCode}
              onOpenSettings={() => setOverlay('settings')}
              onClose={() => setAiOpen(false)}
            />
          </div>
        )}

        {/* Right: Plots & Dashboards */}
        {plotsOpen && <PlotsPanel onClose={() => setPlotsOpen(false)} />}

        {/* Right: Table Metadata */}
        {tableMetaOpen && selectedTableMeta && (
          <TableMetadataPanel
            connId={selectedTableMeta.connId}
            tableName={selectedTableMeta.tableName}
            schemaName={selectedTableMeta.schemaName}
            dbType={selectedTableMeta.dbType}
            onClose={() => setTableMetaOpen(false)}
          />
        )}

        {/* Right: Relationship Map */}
        {relationshipMapOpen && (relationshipMap ? (
          <RelationshipMap
            connId={relationshipMap.connId}
            schemaName={relationshipMap.schemaName}
            dbType={relationshipMap.dbType}
            onTableClick={(name) => openTableMeta(relationshipMap.connId, name, relationshipMap.schemaName ?? '', relationshipMap.dbType)}
            onClose={() => setRelationshipMapOpen(false)}
          />
        ) : (
          <ConnectionChooser
            onChoose={(c) => setMapConnection({ connId: c.id, dbType: toDbType(c.db_type) })}
            onAdd={() => { closeCenterOverlays(); setDataOpen(true) }}
            onClose={() => setRelationshipMapOpen(false)}
          />
        ))}
      </div>

      {/* Status bar */}
      <div className="h-6 shrink-0 prism-bg text-white/95 text-[11px] flex items-center px-3 gap-4 select-none">
        <span className="flex items-center gap-1.5"><span className={`w-1.5 h-1.5 rounded-full ${python === null ? 'bg-rose-400' : 'bg-emerald-300'}`} /> {python === null ? 'Python not found' : python}</span>
        <span className="opacity-90">{currentNotebook ? `${currentNotebook.name} · ${currentNotebook.cells.length} cells` : 'No notebook'}</span>
        <div className="flex-1" />
        {currentNotebook && <span className="opacity-90">Kernel: {running ? 'running' : 'idle'}</span>}
        <span className="opacity-90">UTF-8</span>
        <span className="font-medium">◆ PrismNote</span>
      </div>

      {searchOpen && <UnifiedSearch onClose={() => setSearchOpen(false)} onSelect={openSearchResult} />}
      {overlay === 'command' && (
        <CommandPalette commands={commands} onClose={() => setOverlay(null)} placeholder="Type a command…" />
      )}
      {overlay === 'theme' && (
        <CommandPalette commands={themeCommands} onClose={() => setOverlay(null)} placeholder="Select Color Theme…" />
      )}
      {overlay === 'settings' && (
        <SettingsModal
          onClose={() => setOverlay(null)}
          canAddAccounts={!!auth.status?.can_register && !!auth.user && !auth.user.local}
          theme={theme} setTheme={applyTheme} panels={panels} togglePanel={togglePanel}
        />
      )}
      <KeyboardShortcutsModal isOpen={shortcutsOpen} onClose={() => setShortcutsOpen(false)} />
    </div>
  )
}

export default App
