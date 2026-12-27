/** AI Assistant: actions on, and questions about, the selected cell. */

import { useEffect, useState } from 'react'
import MDPreview from '@uiw/react-markdown-preview'
import { Sparkles, Send, Copy, Check, Settings, RefreshCw, CornerDownLeft, X } from 'lucide-react'
import { askAI, AI_ACTIONS, getSuggestedActions, type AIRequest, type CellLanguage } from '../lib/aiIntegration'
import { activeAiModel, getAiConfig } from '../api/ai'
import { sanitizeForAI } from '../hooks/useAIContext'
import { apiErrorMessage } from '../lib/errors'

export interface AssistantCell {
  id: string
  number: number
  code: string
  language: CellLanguage
  error?: string
}

interface AIAssistantProps {
  cell?: AssistantCell
  /** Put code into a cell; without an id, into a new one. */
  onApply: (code: string, cellId?: string) => void
  onOpenSettings: () => void
  onClose: () => void
}

interface Message {
  role: 'user' | 'assistant'
  text: string
  code?: string
  /** The cell the answer is about. */
  cellId?: string
  failed?: boolean
}

export default function AIAssistant({ cell, onApply, onOpenSettings, onClose }: AIAssistantProps) {
  const [messages, setMessages] = useState<Message[]>([])
  const [input, setInput] = useState('')
  const [isLoading, setIsLoading] = useState(false)
  const [model, setModel] = useState<string | null>()
  const [copied, setCopied] = useState<number | null>(null)

  useEffect(() => {
    const load = () => {
      getAiConfig()
        .then((c) => setModel(activeAiModel(c)))
        .catch(() => setModel(null))
    }
    load()
    window.addEventListener('pn-ai-config', load)
    return () => window.removeEventListener('pn-ai-config', load)
  }, [])

  const add = (message: Message) => setMessages((prev) => [...prev, message])

  const ask = async (label: string, request: Omit<AIRequest, 'language' | 'code'>) => {
    if (isLoading) return
    setIsLoading(true)
    add({ role: 'user', text: label })
    try {
      const answer = await askAI({
        ...request,
        error: request.error && sanitizeForAI(request.error),
        language: cell?.language ?? 'python',
        code: cell && sanitizeForAI(cell.code),
      })
      add({ role: 'assistant', ...answer, cellId: cell?.id })
    } catch (e) {
      add({ role: 'assistant', text: apiErrorMessage(e, 'The AI request failed'), failed: true })
    } finally {
      setIsLoading(false)
    }
  }

  const send = () => {
    const question = input.trim()
    if (!question || isLoading) return
    setInput('')
    void ask(question, { action: 'generate', question })
  }

  const copy = async (index: number, code: string) => {
    await navigator.clipboard.writeText(code)
    setCopied(index)
    setTimeout(() => setCopied(null), 2000)
  }

  return (
    <div className="flex flex-col h-full pn-surface">
      <div className="p-3 border-b pn-bd flex items-center gap-2">
        <Sparkles size={18} className="text-blue-400" />
        <div className="flex-1 min-w-0">
          <h2 className="font-semibold pn-text text-sm">AI Assistant</h2>
          <div className="text-[11px] pn-faint truncate">
            {model === undefined ? '' : (model ?? 'No AI provider set up')}
          </div>
        </div>
        <button onClick={onOpenSettings} className="p-1.5 pn-hover pn-muted rounded" title="AI provider settings">
          <Settings size={16} />
        </button>
        <button onClick={onClose} className="p-1.5 pn-hover pn-muted rounded" title="Close">
          <X size={16} />
        </button>
      </div>

      {cell?.code.trim() && (
        <div className="px-3 py-2 border-b pn-bd">
          <div className="text-xs pn-faint mb-2">Cell {cell.number}</div>
          <div className="grid grid-cols-2 gap-2">
            {getSuggestedActions(cell.language, !!cell.error).map((action) => (
              <button
                key={action}
                onClick={() => ask(`${AI_ACTIONS[action].name} (cell ${cell.number})`, { action, error: cell.error })}
                disabled={isLoading}
                className="px-3 py-1.5 text-xs pn-text bg-blue-500/10 hover:bg-blue-500/20 border border-blue-500/30 rounded-lg transition-colors disabled:opacity-50"
              >
                {AI_ACTIONS[action].name}
              </button>
            ))}
          </div>
        </div>
      )}

      <div className="flex-1 overflow-y-auto p-3 space-y-3">
        {messages.length === 0 && (
          <div className="text-center py-8 pn-faint text-sm">
            <Sparkles size={32} className="mx-auto mb-2 opacity-50" />
            {model === null ? (
              <button onClick={onOpenSettings} className="text-blue-400 underline">
                Choose an AI provider in Settings
              </button>
            ) : (
              <p>Click a cell and choose an action, or ask a question</p>
            )}
          </div>
        )}
        {messages.map((m, i) => (
          <div key={i} className={`flex ${m.role === 'user' ? 'justify-end' : 'justify-start'}`}>
            <div
              className={`max-w-full min-w-0 px-3 py-2 rounded-lg text-sm border ${
                m.role === 'user' ? 'bg-blue-500/15 border-blue-500/30' : 'pn-solid-bg pn-bd'
              } ${m.failed ? 'text-rose-400' : 'pn-text'}`}
            >
              {m.role === 'user' || m.failed ? (
                <p className="whitespace-pre-wrap break-words">{m.text}</p>
              ) : (
                m.text && (
                  <MDPreview source={m.text} style={{ background: 'transparent', color: 'inherit', fontSize: 13 }} />
                )
              )}
              {m.code && (
                <>
                  <pre className="mt-2 p-2 max-h-72 overflow-auto rounded bg-[var(--pn-hover)] text-xs font-mono">{m.code}</pre>
                  <div className="mt-2 flex gap-3 text-xs pn-muted">
                    <button onClick={() => onApply(m.code!, m.cellId)} className="hover:pn-text flex items-center gap-1">
                      <CornerDownLeft size={12} /> {m.cellId ? 'Replace the cell' : 'Add as a cell'}
                    </button>
                    {m.cellId && (
                      <button onClick={() => onApply(m.code!)} className="hover:pn-text">
                        Add as a cell
                      </button>
                    )}
                    <button onClick={() => copy(i, m.code!)} className="hover:pn-text flex items-center gap-1">
                      {copied === i ? <Check size={12} /> : <Copy size={12} />} {copied === i ? 'Copied' : 'Copy'}
                    </button>
                  </div>
                </>
              )}
            </div>
          </div>
        ))}
        {isLoading && (
          <div className="flex items-center gap-2 pn-faint text-sm">
            <RefreshCw size={14} className="animate-spin" /> Thinking…
          </div>
        )}
      </div>

      <div className="p-3 border-t pn-bd flex gap-2">
        <input
          type="text"
          value={input}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => e.key === 'Enter' && send()}
          placeholder={cell ? `Ask about cell ${cell.number}…` : 'Ask for help…'}
          className="flex-1 min-w-0 px-3 py-2 rounded-lg pn-solid-bg border pn-bd text-sm pn-text outline-none focus:border-blue-500/60"
        />
        <button
          onClick={send}
          disabled={isLoading || !input.trim()}
          title="Send"
          className="px-3 py-2 bg-blue-500 hover:bg-blue-600 text-white rounded-lg transition-colors disabled:opacity-50"
        >
          <Send size={16} />
        </button>
      </div>
    </div>
  )
}
