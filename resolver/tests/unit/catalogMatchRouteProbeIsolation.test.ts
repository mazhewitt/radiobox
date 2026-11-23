/**
 * `GET /catalog/match` — the repeated-q rejection envelope and the no-I/O
 * guarantee of the probe. Uses the REAL in-memory `catalogMatch` (seeded via
 * `setCatalogCache`) with every outbound path stubbed and watched: global
 * fetch, the `fetchWithTimeout` helper, and Playwright's browser entry points.
 */
import Fastify from 'fastify'
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

const browserSpies = vi.hoisted(() => ({
  launch: vi.fn(),
  connectOverCDP: vi.fn(),
  launchPersistentContext: vi.fn(),
}))

vi.mock('playwright', () => ({
  chromium: browserSpies,
}))

vi.mock('../../src/fetchUtil.js', async (orig) => {
  const real = await orig<typeof import('../../src/fetchUtil.js')>()
  return { ...real, fetchWithTimeout: vi.fn() }
})

import { registerCatalogMatchRoute } from '../../src/catalogMatchRoute.js'
import { setCatalogCache } from '../../src/mergedSearch.js'
import { fetchWithTimeout } from '../../src/fetchUtil.js'
import type { CatalogEntry } from '../../src/catalog/directory.js'

const ENTRY: CatalogEntry = {
  programme_id: 'b006qykl',
  title: 'In Our Time',
  feed_url: 'https://example.invalid/iot.rss',
  network_id: 'bbc_radio_four',
  last_publish_date: '2026-11-01',
  title_phonetic: ['', ''],
}

async function buildApp() {
  const app = Fastify()
  registerCatalogMatchRoute(app)
  await app.ready()
  return app
}

describe('GET /catalog/match probe isolation', () => {
  let fetchStub: ReturnType<typeof vi.spyOn>

  beforeEach(() => {
    setCatalogCache(new Map([[ENTRY.programme_id, ENTRY]]))
    fetchStub = vi.spyOn(global, 'fetch').mockResolvedValue(new Response('', { status: 404 }))
    vi.mocked(fetchWithTimeout).mockReset()
    browserSpies.launch.mockReset()
    browserSpies.connectOverCDP.mockReset()
    browserSpies.launchPersistentContext.mockReset()
  })

  afterEach(() => {
    fetchStub.mockRestore()
    setCatalogCache(new Map())
  })

  function expectNoIo() {
    expect(fetchStub).not.toHaveBeenCalled()
    expect(fetchWithTimeout).not.toHaveBeenCalled()
    expect(browserSpies.launch).not.toHaveBeenCalled()
    expect(browserSpies.connectOverCDP).not.toHaveBeenCalled()
    expect(browserSpies.launchPersistentContext).not.toHaveBeenCalled()
  }

  // spec: content-resolution-service/a-repeated-query-parameter-is-rejected-not-crashed-on
  it('rejects a repeated q with HTTP 400 and the validation error envelope, never a 500', async () => {
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=a&q=b' })

    expect(res.statusCode).toBe(400)
    expect(res.statusCode).not.toBe(500)
    expect(res.json()).toEqual({
      error: { kind: 'validation', message: expect.any(String) },
    })
    expectNoIo()
  })

  // spec: content-resolution-service/the-probe-never-blocks-on-i-o
  it('answers from the in-memory catalog with no fetch and no browser page', async () => {
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=in%20our%20time' })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toMatchObject({ pid: 'b006qykl', title: 'In Our Time', source: 'directory' })
    expectNoIo()
  })
})
