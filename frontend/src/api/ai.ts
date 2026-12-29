import axios from 'axios'

const API = '/api'

export interface AIResult {
  suggestion: string
}

/** Rewrite a cell's code from a natural-language instruction (Cmd+K). */
export async function aiEdit(
  code: string,
  instruction: string,
  context?: string,
  language?: string,
): Promise<string> {
  const res = await axios.post<AIResult>(`${API}/ai/edit`, { code, instruction, context, language })
  return res.data.suggestion
}

/** Write a SQL query for a question, from the names of the tables and columns
 * of a database, or of the notebook's DataFrames. */
export async function aiSql(question: string, connectionId?: string, notebookId?: string): Promise<string> {
  const res = await axios.post<AIResult>(`${API}/ai/sql`, {
    question,
    connection_id: connectionId,
    notebook_id: notebookId,
  })
  return res.data.suggestion
}

/** Ask the model to fix code given its error text. Returns corrected code. */
export async function aiFix(code: string, error: string, language?: string): Promise<string> {
  const res = await axios.post<AIResult>(`${API}/ai/fix`, { code, error, language })
  return res.data.suggestion
}

/** Get a short natural-language explanation of a cell. */
export async function aiExplain(code: string, language?: string): Promise<string> {
  const res = await axios.post<AIResult>(`${API}/ai/explain`, { code, language })
  return res.data.suggestion
}

export interface AIConfigDetail {
  configured: boolean
  provider: 'ollama' | 'claude' | 'openai' | null
  ollama_url: string | null
  ollama_model: string | null
  claude_model: string | null
  openai_model: string | null
  claude_key_set: boolean
  openai_key_set: boolean
  tavily_key_set: boolean
}

export interface AIConfigInput {
  provider: 'ollama' | 'claude' | 'openai'
  ollama_url?: string
  ollama_model?: string
  claude_api_key?: string
  claude_model?: string
  openai_api_key?: string
  openai_model?: string
  tavily_api_key?: string
}

/** Provider-agnostic chat for the agent panel (Claude/OpenAI via backend). */
export async function aiChat(
  messages: { role: string; content: string }[],
  system?: string,
): Promise<string> {
  const res = await axios.post<{ reply: string }>(`${API}/ai/chat`, { messages, system })
  return res.data.reply
}

// Selectable models per cloud provider: the current Claude ones, then older
// ones that are still served, and common OpenAI ones.
export const CLAUDE_MODELS = [
  'claude-opus-5-6', 'claude-sonnet-5-6', 'claude-haiku-5-5', 'claude-fable-5-2',
  'claude-opus-4-8', 'claude-sonnet-4-6', 'claude-haiku-4-5-20251001', 'claude-fable-5',
]
export const OPENAI_MODELS = ['gpt-4o', 'gpt-4o-mini', 'gpt-4-turbo', 'gpt-4']

/** Read the active AI config (provider + non-secret fields; key presence only). */
export async function getAiConfig(): Promise<AIConfigDetail> {
  const res = await axios.get<AIConfigDetail>(`${API}/ai/config`)
  // The chat and autocomplete call Ollama from the browser, at the same address.
  if (res.data.ollama_url) localStorage.setItem('pn-ollama', res.data.ollama_url)
  return res.data
}

/** Persist the AI provider config; hot-swaps the backend engine. */
export async function setAiConfig(cfg: AIConfigInput): Promise<void> {
  await axios.post(`${API}/ai/config`, cfg)
}

/** Single source of truth for the local Ollama endpoint (chat agent + inline
 *  autocomplete). Set in Settings → AI. */
export const ollamaEndpoint = (): string =>
  localStorage.getItem('pn-ollama') || 'http://localhost:11434'

export interface WebResult {
  title: string
  url: string
  content: string
}

/** Search the web, with the Tavily key and options from Settings. */
export async function webSearch(query: string): Promise<WebResult[]> {
  const res = await axios.post<{ results: WebResult[] }>(`${API}/ai/web-search`, {
    query,
    count: parseInt(localStorage.getItem('pn-search-results') || '5', 10),
    thorough: localStorage.getItem('pn-search-depth') === 'advanced',
  })
  return res.data.results
}

/** Provider and model in use, or null if none can answer. */
export function activeAiModel(c: AIConfigDetail): string | null {
  if (c.provider === 'claude') return c.claude_key_set ? `Claude · ${c.claude_model || 'default model'}` : null
  if (c.provider === 'openai') return c.openai_key_set ? `OpenAI · ${c.openai_model || 'no model chosen'}` : null
  return c.provider ? `Ollama · ${c.ollama_model || 'first installed model'}` : null
}
