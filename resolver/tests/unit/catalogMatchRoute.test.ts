/**
 * Unit tests for `registerCatalogMatchRoute` — `GET /catalog/match`.
 * Exercises the real route registration (not a duplicated inline handler),
 * mirroring the pattern in playRoute.test.ts. No browser, no network.
 */
import Fastify from 'fastify'
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

// ── Mock the catalogMatch dependency ────────────────────────────────────────

vi.mock('../../src/mergedSearch.js', () => ({
  catalogMatch: vi.fn(),
}))

// ── Imports after mocks ─────────────────────────────────────────────────────

import { registerCatalogMatchRoute } from '../../src/catalogMatchRoute.js'
import { catalogMatch } from '../../src/mergedSearch.js'

async function buildApp() {
  const app = Fastify()
  registerCatalogMatchRoute(app)
  await app.ready()
  return app
}

// ── Tests ─────────────────────────────────────────────────────────────────────

describe('GET /catalog/match', () => {
  let fetchStub: ReturnType<typeof vi.spyOn>

  beforeEach(() => {
    vi.mocked(catalogMatch).mockReset()
    // This route must never touch the network — stub global.fetch so any
    // accidental fetch call is caught rather than silently reaching the wire.
    fetchStub = vi.spyOn(global, 'fetch').mockResolvedValue(new Response('', { status: 404 }))
  })

  afterEach(() => {
    fetchStub.mockRestore()
  })

  it('returns 200 with the match on a hit', async () => {
    vi.mocked(catalogMatch).mockReturnValueOnce({ pid: 'b006qykl', title: 'In Our Time', score: 1 })
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=in%20our%20time' })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ pid: 'b006qykl', title: 'In Our Time', score: 1 })
    expect(catalogMatch).toHaveBeenCalledWith('in our time')
    expect(fetchStub).not.toHaveBeenCalled()
  })

  // spec: content-resolution-service/a-non-programme-query-returns-null
  it('returns 200 with a null body on a miss', async () => {
    vi.mocked(catalogMatch).mockReturnValueOnce(null)
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=billie%20eilish' })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toBeNull()
    expect(fetchStub).not.toHaveBeenCalled()
  })

  // spec: content-resolution-service/a-missing-or-blank-query-is-rejected-without-scanning
  it('returns 400 for a missing q and does not scan the catalog', async () => {
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match' })

    expect(res.statusCode).toBe(400)
    expect(catalogMatch).not.toHaveBeenCalled()
    expect(fetchStub).not.toHaveBeenCalled()
  })

  // spec: content-resolution-service/a-missing-or-blank-query-is-rejected-without-scanning
  it('returns 400 for a whitespace-only q and does not scan the catalog', async () => {
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=%20%20%20' })

    expect(res.statusCode).toBe(400)
    expect(catalogMatch).not.toHaveBeenCalled()
    expect(fetchStub).not.toHaveBeenCalled()
  })

  // Fastify parses a repeated key into an array. Calling .trim() on that threw
  // an unhandled 500 — on the latency-critical routing path, where a malformed
  // probe must degrade to a clean rejection the caller can fall through on.
  it('returns 400 — not 500 — for a repeated q parameter', async () => {
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=a&q=b' })

    expect(res.statusCode).toBe(400)
    expect(catalogMatch).not.toHaveBeenCalled()
  })

  // spec: content-resolution-service/a-missing-or-blank-query-is-rejected-without-scanning
  it('rejects with the resolver error envelope', async () => {
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match' })

    expect(res.json()).toMatchObject({ error: { kind: 'validation', message: expect.any(String) } })
  })
})
