/**
 * The AI Assistant's actions: what is asked for each, and how the answer is
 * split into text and code. The provider and its key are set under Settings,
 * and the server makes the call.
 */

import { aiChat } from '../api/ai'
import { LANGUAGES } from './languages'
import type { CellLanguage } from './languages'

export type { CellLanguage }

export type AIAction =
  | 'explain'
  | 'fix'
  | 'optimize'
  | 'generate'
  | 'debug'
  | 'test'
  | 'document'
  | 'refactor'

export interface AIRequest {
  action: AIAction
  language: CellLanguage
  code?: string
  /** The error the code gives. */
  error?: string
  /** For `generate`: what the user asked for. */
  question?: string
}

export interface AIResponse {
  text: string
  code?: string
}

export const AI_ACTIONS: Record<AIAction, { name: string; ask: string }> = {
  explain: { name: 'Explain Code', ask: 'Explain this {language} code in simple terms.' },
  fix: { name: 'Fix Error', ask: 'Fix this {language} code, which gives an error.' },
  optimize: { name: 'Optimize', ask: 'Optimize this {language} code for performance.' },
  generate: { name: 'Ask', ask: '' },
  debug: { name: 'Debug', ask: 'Help debug this {language} code: find the cause and say how to check it.' },
  test: { name: 'Write Tests', ask: 'Write {language} tests for this code.' },
  document: { name: 'Document', ask: 'Add documentation and comments to this {language} code.' },
  refactor: { name: 'Refactor', ask: 'Refactor this {language} code to be easier to read and maintain.' },
}

export function buildPrompt({ action, language, code, error, question }: AIRequest): string {
  const name = LANGUAGES[language]?.name ?? language
  // A replacer function, as `$&` in a string would be special.
  const parts = [question ?? AI_ACTIONS[action].ask.replace('{language}', () => name)]
  if (code?.trim()) {
    parts.push(`${question ? `The ${name} cell the user is in:\n` : ''}\`\`\`${language}\n${code}\n\`\`\``)
  }
  if (error) parts.push(`Its error:\n${error}`)
  return parts.join('\n\n')
}

/** Split an answer into its first code block, which can replace the cell, and
 * the text. Any further code stays in the text. */
export function parseAnswer(answer: string): AIResponse {
  const block = /```[^\n]*\n([\s\S]*?)\n?```/.exec(answer)
  if (!block) return { text: answer.trim() }
  const text = answer.slice(0, block.index) + answer.slice(block.index + block[0].length)
  return { text: text.trim(), code: block[1] }
}

export async function askAI(request: AIRequest): Promise<AIResponse> {
  const name = LANGUAGES[request.language]?.name ?? request.language
  const system =
    `You are an expert ${name} programmer helping inside a data-science notebook. ` +
    'Be clear and brief. When your answer changes or adds code, give the complete new code ' +
    'of the cell first, in one fenced block, so that it can replace the cell.'
  return parseAnswer(await aiChat([{ role: 'user', content: buildPrompt(request) }], system))
}

/** The actions that make sense for a cell. */
export function getSuggestedActions(language: CellLanguage, hasError: boolean): AIAction[] {
  // Markdown and raw cells do not run.
  const runs = LANGUAGES[language]?.features.execution ?? true
  const actions: AIAction[] = runs
    ? ['explain', 'optimize', 'test', 'document', 'refactor']
    : ['explain', 'refactor']
  return hasError ? ['fix', 'debug', ...actions] : actions
}
