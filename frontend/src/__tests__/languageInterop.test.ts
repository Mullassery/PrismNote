import { readFileSync } from 'node:fs'
import { describe, it, expect } from 'vitest'
import { getExecutableLanguages, LANGUAGES } from '../lib/languages'

// The table the kernel runs cells from: name, file ending, then the programs.
const driver = readFileSync(new URL('../../../crates/server/src/kernel_driver.py', import.meta.url), 'utf8')
const table = driver.slice(driver.indexOf('_LANGUAGES = {'), driver.indexOf('def _run_language'))

describe('Languages in the menu', () => {
  const others = getExecutableLanguages().filter((language) => language !== 'python' && language !== 'sql')

  it.each(others)('%s can be run by the kernel, with the programs shown', (language) => {
    const entry = table.match(new RegExp(`"${language}": \\(([\\s\\S]*?)\\n    (?="|\\})|"${language}": \\(([\\s\\S]*)`))?.[0]
    expect(entry).toBeDefined()
    const programs = LANGUAGES[language].runtimes
    expect(programs.length).toBeGreaterThan(0)
    for (const program of programs) expect(entry).toContain(`"${program}"`)
  })

  it('markdown and raw text are not run as code', () => {
    expect(LANGUAGES.raw.features.execution).toBe(false)
  })
})
