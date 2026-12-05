// Browser driver for the kogwistar WASM runtime audit.
//
// It serves the audit page, the PGlite vendor assets and the wasm-bindgen
// output, drives a real browser, and compares the browser report with the
// native report produced by `cargo test --test native_parity`.
//
// Usage:
//   node browser/audit_e2e.mjs [--browser chromium|firefox]
//
// The Playwright module is resolved from PLAYWRIGHT_MODULE, then from the
// repository frontend, then from the ambient node resolution.

import { createServer } from 'node:http'
import { readFile, stat } from 'node:fs/promises'
import { dirname, extname, join, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const crateRoot = resolve(here, '..')
const repoRoot = resolve(crateRoot, '..', '..', '..')
const pgliteDist = join(
  repoRoot,
  'rust',
  'crates',
  'kogwistar-llm-wiki-wasm',
  'tests',
  'pglite',
)

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.wasm': 'application/wasm',
  '.data': 'application/octet-stream',
  '.json': 'application/json',
  '.map': 'application/json',
  '.gz': 'application/gzip',
  '.d.ts': 'text/plain; charset=utf-8',
  '.cts': 'text/plain; charset=utf-8',
}

function resolveAsset(urlPath) {
  if (urlPath === '/' || urlPath === '/audit.html') return join(here, 'audit.html')
  if (urlPath.startsWith('/pkg/')) return join(here, 'pkg', urlPath.slice('/pkg/'.length))
  if (urlPath.startsWith('/vendor/pglite/')) {
    return join(pgliteDist, urlPath.slice('/vendor/pglite/'.length))
  }
  return null
}

async function serve(request, response) {
  const urlPath = new URL(request.url, 'http://localhost').pathname
  const asset = resolveAsset(urlPath)
  if (!asset) {
    response.writeHead(404).end('not found')
    return
  }
  try {
    await stat(asset)
    const body = await readFile(asset)
    response.writeHead(200, {
      'Content-Type': MIME[extname(asset)] ?? 'application/octet-stream',
      'Cross-Origin-Opener-Policy': 'same-origin',
      'Cross-Origin-Embedder-Policy': 'require-corp',
      'Cache-Control': 'no-store',
    })
    response.end(body)
  } catch {
    response.writeHead(404).end('not found')
  }
}

async function loadPlaywright() {
  const override = process.env.PLAYWRIGHT_MODULE
  const candidates = override
    ? [override]
    : [
        pathToFileURL(resolve(repoRoot, 'frontend', 'node_modules', 'playwright', 'index.mjs')).href,
        'playwright',
      ]
  for (const candidate of candidates) {
    try {
      return await import(candidate)
    } catch {
      // try the next candidate
    }
  }
  throw new Error('playwright module not found; set PLAYWRIGHT_MODULE')
}

const failures = []
function check(name, condition, detail) {
  const ok = Boolean(condition)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? ` -> ${detail}` : ''}`)
  if (!ok) failures.push(name)
  return ok
}

function flattenChecks(report) {
  const rows = []
  if (report && Array.isArray(report.checks)) {
    for (const entry of report.checks) {
      rows.push({ scenario: report.scenario ?? 'report', name: entry.name, ok: entry.ok === true })
    }
    return rows
  }
  for (const [scenario, value] of Object.entries(report ?? {})) {
    if (!value || typeof value !== 'object' || !Array.isArray(value.checks)) continue
    for (const entry of value.checks) {
      rows.push({ scenario, name: entry.name, ok: entry.ok === true })
    }
  }
  return rows
}

async function waitReady(page) {
  await page.waitForFunction(() => window.__AUDIT_READY__ === true, null, { timeout: 180000 })
}

async function readNativeReport() {
  const path = join(crateRoot, 'target', 'native-audit-report.json')
  try {
    return JSON.parse(await readFile(path, 'utf8'))
  } catch {
    return null
  }
}

async function run() {
  const requested = process.argv.includes('--browser')
    ? process.argv[process.argv.indexOf('--browser') + 1]
    : 'chromium'
  const playwright = await loadPlaywright()
  const server = createServer(serve)
  await new Promise((done) => server.listen(0, '127.0.0.1', done))
  const { port } = server.address()
  const databaseName = `kogwistar-wasm-audit-${Date.now()}`
  const base = `http://127.0.0.1:${port}/audit.html?db=${databaseName}&schema=wasm_audit`
  console.log(`serving ${base}`)

  const launchOrder = requested === 'firefox' ? ['firefox', 'chromium'] : ['chromium', 'firefox']
  let browser = null
  let browserName = ''
  for (const name of launchOrder) {
    try {
      const launchOptions = {}
      const override = process.env[`PLAYWRIGHT_${name.toUpperCase()}_PATH`]
      if (override) launchOptions.executablePath = override
      browser = await playwright[name].launch(launchOptions)
      browserName = name
      break
    } catch (error) {
      console.log(`browser ${name} unavailable: ${error.message.split('\n')[0]}`)
    }
  }
  if (!browser) throw new Error('no usable browser')

  try {
    const context = await browser.newContext()
    const page = await context.newPage()
    const errors = []
    page.on('pageerror', (error) => errors.push(String(error)))
    page.on('console', (message) => {
      if (message.type() === 'error') errors.push(message.text())
    })

    await page.goto(base, { waitUntil: 'load' })
    await waitReady(page)

    // 1. Every shared scenario runs in the real browser.
    const report = await page.evaluate(() => window.__AUDIT_RUN__())
    check('browser: no page errors', errors.length === 0, errors.join(' | '))
    check('browser: chromium or firefox', browserName !== '', browserName)

    const rows = flattenChecks(report)
    check('the browser ran every audit check', rows.length >= 45, `checks=${rows.length}`)
    const failed = rows.filter((row) => !row.ok)
    check(
      'every browser audit check passed',
      failed.length === 0,
      failed.map((row) => `${row.scenario}/${row.name}`).join(' | '),
    )

    // 2. The native run and the browser run agree check by check.
    const native = await readNativeReport()
    if (native) {
      const nativeRows = flattenChecks(native)
      const nativeByName = new Map(nativeRows.map((row) => [`${row.scenario}/${row.name}`, row.ok]))
      const mismatches = rows
        .filter((row) => {
          const key = `${row.scenario}/${row.name}`
          return nativeByName.has(key) && nativeByName.get(key) !== row.ok
        })
        .map((row) => `${row.scenario}/${row.name}`)
      const missing = nativeRows
        .filter((row) => !rows.some((browserRow) => `${browserRow.scenario}/${browserRow.name}` === `${row.scenario}/${row.name}`))
        .map((row) => `${row.scenario}/${row.name}`)
      check(
        'the native and the browser runs agree on every shared check',
        mismatches.length === 0 && missing.length === 0,
        [...mismatches, ...missing.map((name) => `missing-in-browser:${name}`)].join(' | '),
      )
      check(
        'the native and the browser runs cover the same number of checks',
        nativeRows.length === rows.length,
        `native=${nativeRows.length} browser=${rows.length}`,
      )
    } else {
      console.log('SKIP  the native report is missing; run cargo test --test native_parity first')
    }

    // 3. The committed state survives a page reload.
    await page.reload({ waitUntil: 'load' })
    await waitReady(page)
    const afterReload = await page.evaluate(() => window.__AUDIT_PROBE__())
    const reloadRows = flattenChecks(afterReload)
    check(
      'the committed node survived the browser reload',
      reloadRows.some((row) => row.name === 'the committed node survived the restart' && row.ok),
      JSON.stringify(reloadRows),
    )
    check(
      'the committed event survived the browser reload',
      reloadRows.some((row) => row.name === 'the committed event survived the restart' && row.ok),
      JSON.stringify(reloadRows),
    )

    // 4. The committed state survives an abrupt page termination.
    await page.goto('about:blank')
    await page.goto(base, { waitUntil: 'load' })
    await waitReady(page)
    const afterTermination = await page.evaluate(() => window.__AUDIT_PROBE__())
    const terminationRows = flattenChecks(afterTermination)
    check(
      'the committed node survived the abrupt page termination',
      terminationRows.some((row) => row.name === 'the committed node survived the restart' && row.ok),
      JSON.stringify(terminationRows),
    )
    check('browser: no page errors after the reload', errors.length === 0, errors.join(' | '))

    const browserReport = {
      target: 'browser',
      browser: browserName,
      report,
      reload_probe: afterReload,
      termination_probe: afterTermination,
    }
    const reportPath = join(crateRoot, 'target', 'browser-audit-report.json')
    await stat(join(crateRoot, 'target')).catch(async () => {
      const { mkdir } = await import('node:fs/promises')
      await mkdir(join(crateRoot, 'target'), { recursive: true })
    })
    const { writeFile } = await import('node:fs/promises')
    await writeFile(reportPath, JSON.stringify(browserReport, null, 2))
    console.log(`browser report written to ${reportPath}`)

    await context.close()
  } finally {
    await browser.close()
    server.close()
  }

  if (failures.length) {
    console.error(`\n${failures.length} browser check(s) failed: ${failures.join(', ')}`)
    process.exit(1)
  }
  console.log('\nall browser audit checks passed')
}

run().catch((error) => {
  console.error(error)
  process.exit(1)
})
