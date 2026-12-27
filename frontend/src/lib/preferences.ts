// Choices made in Settings, kept in this browser.

export type DefaultCellLanguage = 'python' | 'sql' | 'javascript'

/** Language of new cells. Anything unexpected in storage counts as Python. */
export function defaultCellLanguage(): DefaultCellLanguage {
  const saved = localStorage.getItem('pn-default-lang')
  return saved === 'sql' || saved === 'javascript' ? saved : 'python'
}

/** Off unless turned on, as it writes over the opened file. */
export const autoSaveOn = () => localStorage.getItem('pn-save-automatically') === 'true'

/** How many characters of a text output to show at first. */
export function outputLimit(): number {
  const saved = parseInt(localStorage.getItem('pn-output-trunc') || '', 10)
  return saved > 0 ? saved : 10_000
}
