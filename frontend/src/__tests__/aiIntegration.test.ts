import { beforeEach, describe, expect, it, vi } from 'vitest'
import { askAI, buildPrompt, getSuggestedActions, parseAnswer } from '../lib/aiIntegration'
import { aiChat } from '../api/ai'

vi.mock('../api/ai', () => ({ aiChat: vi.fn() }))

describe('AI Assistant', () => {
  beforeEach(() => vi.mocked(aiChat).mockReset())

  it('offers fixing first when the cell failed', () => {
    expect(getSuggestedActions('python', false)).not.toContain('fix')
    expect(getSuggestedActions('rust', true).slice(0, 2)).toEqual(['fix', 'debug'])
  })

  it('does not offer to optimize or test text', () => {
    expect(getSuggestedActions('markdown', false)).toEqual(['explain', 'refactor'])
  })

  it('sends the code and the error unchanged', () => {
    const code = 're.sub("a", "$& $1 {language}", s)'
    const prompt = buildPrompt({ action: 'fix', language: 'python', code, error: 'NameError: re' })
    expect(prompt).toContain('Fix this Python code')
    expect(prompt).toContain(code)
    expect(prompt).toContain('NameError: re')
  })

  it("sends the user's own question", () => {
    const prompt = buildPrompt({ action: 'generate', language: 'sql', question: 'Count the rows' })
    expect(prompt).toBe('Count the rows')
  })

  it('separates the code from the text, keeping its indentation', () => {
    expect(parseAnswer('Here:\n```python\n  x = 1\n\n  y = 2\n```\nDone.')).toEqual({
      text: 'Here:\n\nDone.',
      code: '  x = 1\n\n  y = 2',
    })
    expect(parseAnswer('Just text')).toEqual({ text: 'Just text' })
  })

  it('asks the provider set up on the server, and passes its error on', async () => {
    vi.mocked(aiChat).mockResolvedValueOnce('It adds.')
    expect(await askAI({ action: 'explain', language: 'python', code: '1 + 1' })).toEqual({ text: 'It adds.' })
    expect(vi.mocked(aiChat).mock.calls[0][0][0].content).toContain('1 + 1')

    vi.mocked(aiChat).mockRejectedValueOnce(new Error('No AI provider is set up'))
    await expect(askAI({ action: 'explain', language: 'python', code: '1' })).rejects.toThrow('No AI provider')
  })
})
