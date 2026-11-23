/**
 * browser-control: POST /navigate with a malformed or unreachable URL, driven
 * through the real registerBrowserRoutes handler against a real headless
 * Chromium page. Only getPage is redirected to that page; the browser is
 * first parked on a page served by a local HTTP server, so the "previous page"
 * exists and a restore would be visible. Everything stays on 127.0.0.1: the
 * unreachable URL is a port that was bound and then released.
 *
 * Needs a Chromium binary (Playwright's own, the container's /usr/bin/chromium,
 * or a local Google Chrome); skipped when none is installed.
 */
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest'
import Fastify from 'fastify'
import http from 'node:http'
import { existsSync } from 'node:fs'
import type { AddressInfo } from 'node:net'
import { chromium, type Browser, type Page } from 'playwright'

const live = vi.hoisted(() => ({ page: null as unknown }))

vi.mock('../../src/browser.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/browser.js')>()),
  getPage: vi.fn(async () => live.page),
}))

import { registerBrowserRoutes } from '../../src/browserRoutes.js'

function findChromium(): string | undefined {
  const candidates = [
    (() => { try { return chromium.executablePath() } catch { return '' } })(),
    '/usr/bin/chromium',
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  ]
  return candidates.find((p) => p && existsSync(p))
}

const CHROMIUM = findChromium()
const ERROR_PAGE_DEADLINE_MS = 10_000
const SETTLE_WINDOW_MS = 2_000

async function listen(server: http.Server): Promise<number> {
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  return (server.address() as AddressInfo).port
}

async function releasedPort(): Promise<number> {
  const probe = http.createServer()
  const port = await listen(probe)
  await new Promise<void>((resolve) => probe.close(() => resolve()))
  return port
}

async function postNavigate(target: string) {
  const app = Fastify({ logger: false })
  registerBrowserRoutes(app, { debugRoutes: false })
  await app.ready()
  try {
    return await app.inject({ method: 'POST', url: '/navigate', payload: { url: target } })
  } finally {
    await app.close()
  }
}

/**
 * Polls page.url() until it reaches Chromium's error page (bounded deadline),
 * then keeps watching for a settle window: a restore issued after the failed
 * goto lands only after the error page commits, so proving "not restored"
 * means proving the URL does not move on. Returns every distinct URL seen.
 */
async function urlsAfterFailedNavigation(page: Page): Promise<string[]> {
  const seen = [page.url()]
  const record = () => { if (seen[seen.length - 1] !== page.url()) seen.push(page.url()) }
  const deadline = Date.now() + ERROR_PAGE_DEADLINE_MS
  while (!seen[seen.length - 1].startsWith('chrome-error://') && Date.now() < deadline) {
    await page.waitForTimeout(50)
    record()
  }
  const settleUntil = Date.now() + SETTLE_WINDOW_MS
  while (Date.now() < settleUntil) {
    await page.waitForTimeout(50)
    record()
  }
  return seen
}

describe.skipIf(!CHROMIUM)('/navigate to an invalid URL (real Chromium)', () => {
  let browser: Browser
  let page: Page
  let previousUrl: string
  const previousSite = http.createServer((_req, res) => {
    res.setHeader('content-type', 'text/html')
    res.end('<title>Previous page</title><p>previous</p>')
  })

  beforeAll(async () => {
    previousUrl = `http://127.0.0.1:${await listen(previousSite)}/`
    browser = await chromium.launch({ executablePath: CHROMIUM, headless: true })
    page = await browser.newPage()
    live.page = page
  }, 60_000)

  afterAll(async () => {
    await browser?.close()
    await new Promise<void>((resolve) => previousSite.close(() => resolve()))
  })

  async function parkOnPreviousPage() {
    await page.goto(previousUrl)
    expect(page.url()).toBe(previousUrl)
  }

  // spec: browser-control/navigate-to-an-invalid-url
  it('returns a descriptive error for a malformed URL', async () => {
    await parkOnPreviousPage()

    const res = await postNavigate('not a url')

    expect(res.statusCode).toBe(502)
    expect(res.json().error).toContain('Cannot navigate to invalid URL')
  }, 30_000)

  // spec: browser-control/navigate-to-an-invalid-url
  it('returns a descriptive error for an unreachable URL and leaves the browser on the Chromium error page', async () => {
    await parkOnPreviousPage()
    const unreachable = `http://127.0.0.1:${await releasedPort()}/`

    const res = await postNavigate(unreachable)

    expect(res.statusCode).toBe(502)
    const { error } = res.json()
    expect(error).toContain('net::ERR_CONNECTION_REFUSED')
    expect(error).toContain(unreachable)
    // Not restored: the page ends on Chromium's own error page, not the previous page.
    const seen = await urlsAfterFailedNavigation(page)
    expect(seen[seen.length - 1]).toMatch(/^chrome-error:\/\//)
    expect(seen.slice(seen.findIndex((u) => u.startsWith('chrome-error://')))).not.toContain(previousUrl)
  }, 30_000)
})
