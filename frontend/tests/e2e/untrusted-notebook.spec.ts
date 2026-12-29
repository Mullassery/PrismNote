import { test, expect, type Page } from '@playwright/test'

/**
 * A notebook file can come from anyone, and its saved outputs are shown as
 * soon as it is opened. None of its HTML may run as part of the app, whose
 * API can run code and read files. The backend is mocked; its own refusal of
 * other origins is tested in `crates/server/src/middleware/cors.rs`.
 */

const output = (html: string, output_type = 'display_data') => ({
  output_type,
  metadata: {},
  data: { 'text/html': [html] },
})

const code = (id: string, ...outputs: object[]) => ({ cell_type: 'code', id, metadata: {}, source: ['1'], execution_count: 1, outputs })

const attack = (name: string) => `window.PWNED = '${name}'; parent.PWNED = '${name}'`

const NOTEBOOK = {
  nbformat: 4,
  nbformat_minor: 5,
  metadata: {},
  cells: [
    code('handler', output(`<b>plain output</b><img src=x onerror="${attack('handler')}">`)),
    code('result', output(`<b>result output</b><svg onload="${attack('svg')}"></svg>`, 'execute_result')),
    code(
      'chart',
      output(`<p id="chart">waiting</p><script>
        let seen = 'nothing'
        try { ${attack('script')}; seen = parent.document.title } catch { /* as it should */ }
        document.getElementById('chart').textContent = 'chart ran, saw ' + seen + ', origin ' + origin
      </script>`),
    ),
    {
      cell_type: 'markdown',
      id: 'md',
      metadata: {},
      source: [
        '**bold text** <u>underlined</u>\n\n',
        `<iframe srcdoc="<script>${attack('srcdoc')}</script>"></iframe>\n\n`,
        `<img src="x" onerror="${attack('md handler')}">\n\n`,
        `[link](javascript:${encodeURIComponent(attack('link'))})\n`,
      ],
    },
  ],
}

async function openNotebook(page: Page, notebook: object = NOTEBOOK) {
  // Not '**/api/**', which would also match the app's own `src/api` modules.
  await page.route((url) => url.pathname.startsWith('/api/'), (route) => {
    const path = new URL(route.request().url()).pathname
    if (path === '/api/fs/list') {
      return route.fulfill({ json: { path: '/nb', parent: null, entries: [{ name: 'shared.ipynb', path: '/nb/shared.ipynb', is_dir: false }] } })
    }
    if (path === '/api/fs/read') return route.fulfill({ json: { content: JSON.stringify(notebook) } })
    return route.fulfill({ status: 404, json: { error: 'not mocked' } })
  })
  await page.goto('/')
  // Shown only by browsers that can also open folders themselves.
  const browse = page.getByRole('button', { name: 'Browse server files' })
  const file = page.getByText('shared.ipynb')
  await expect(browse.or(file).first()).toBeVisible()
  if (await browse.isVisible()) await browse.click()
  await file.first().dblclick()
}

test('HTML in a notebook cannot act as the app', async ({ page }) => {
  await openNotebook(page)

  // Harmless content is still shown...
  await expect(page.getByText('result output', { exact: true })).toBeVisible()
  await expect(page.getByText('bold text', { exact: true })).toBeVisible()
  await expect(page.locator('u', { hasText: 'underlined' })).toBeVisible()
  // ...and charts run, but in a frame that cannot see the app.
  const chart = page.frameLocator('iframe[title="Cell output"]').locator('#chart')
  await expect(chart).toHaveText('chart ran, saw nothing, origin null')

  await expect(page.locator('iframe')).toHaveCount(1)
  await expect(page.locator('iframe')).toHaveAttribute('sandbox', 'allow-scripts')
  await expect(page.getByText('link', { exact: true })).not.toHaveAttribute('href', /javascript/i)
  expect(await page.evaluate(() => (window as unknown as { PWNED?: string }).PWNED)).toBeUndefined()
})

test('a framed output is as tall as its content', async ({ page }) => {
  await openNotebook(page)
  const height = async () => (await page.locator('iframe[title="Cell output"]').boundingBox())?.height
  await expect.poll(height).toBeLessThan(120)
})

// Chart libraries load first and draw later, often while out of view, where
// browsers do not run a frame's resize observers.
test('a framed output grows when its chart is drawn late and out of view', async ({ page }) => {
  const late = `<div id="late"></div><script>
    setTimeout(() => { document.getElementById('late').innerHTML = '<div style="height:450px">drawn</div>' }, 700)
  </script>`
  const filler = Array.from({ length: 6 }, (_, i) => code(`filler${i}`, output(`<p>filler ${i}</p>`)))
  await openNotebook(page, { ...NOTEBOOK, cells: [...filler, code('late', output(late))] })
  const frame = page.locator('iframe[title="Cell output"]')
  await expect(frame).not.toBeInViewport()
  await expect.poll(async () => (await frame.boundingBox())?.height).toBeGreaterThan(449)
  await expect(frame).not.toBeInViewport()
})
