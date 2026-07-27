/**
 * Unit tests for the `catalogMatch` helper — a bare-lookup against the
 * seeded catalog cache that returns the best-scoring entry (or null).
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { CatalogEntry } from '../../src/catalog/directory.js'

// ── Mocks ───────────────────────────────────────────────────────────────────────

// This file must never let a real fetch happen.  The file-level hook stubs
// `global.fetch` to resolve a 404 ("nothing to probe") by default for every
// test, matching the hygiene rule already established in mergedSearch.test.ts.
vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(async () => []),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

// ── Imports after mocks ─────────────────────────────────────────────────────────

import Fastify from 'fastify'
import { setCatalogCache, catalogMatch } from '../../src/mergedSearch.js'
import { registerCatalogMatchRoute } from '../../src/catalogMatchRoute.js'
import { phoneticEncode } from '../../src/catalog/directory.js'

// ── Network isolation ───────────────────────────────────────────────────────────

let fetchStub: ReturnType<typeof vi.spyOn>

beforeEach(() => {
  fetchStub = vi.spyOn(global, 'fetch').mockResolvedValue(new Response('', { status: 404 }))
})

// ── Helpers ──────────────────────────────────────────────────────────────────────

function makeEntry(pid: string, title: string, lastPublishDate = ''): CatalogEntry {
  return {
    programme_id: pid,
    title,
    feed_url: `https://podcasts.files.bbci.co.uk/${pid}.rss`,
    network_id: 'radio4',
    last_publish_date: lastPublishDate,
    title_phonetic: phoneticEncode(title),
  }
}

// ── Tests ────────────────────────────────────────────────────────────────────────

describe('catalogMatch', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  // 1. Exact catalog title match returns the entry with a valid score
  it('returns the exact catalog title match', () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))

    const result = catalogMatch('in our time')

    expect(result).toMatchObject({
      pid: 'b006qykl',
      title: 'In Our Time',
    })
    expect(result!.score).toBeGreaterThanOrEqual(0)
    expect(result!.score).toBeLessThanOrEqual(1)
  })

  // 2. A query that scores zero against every title returns null
  it('returns null for a query that scores zero against every title', () => {
    setCatalogCache(new Map([
      ['b006qykl', makeEntry('b006qykl', 'In Our Time')],
      ['b006qnmr', makeEntry('b006qnmr', 'The Archers')],
    ]))

    const result = catalogMatch('billie eilish')

    expect(result).toBeNull()
  })

  // 3. An empty catalog returns null for any query
  it('returns null when the catalog is empty', () => {
    setCatalogCache(new Map())

    const result = catalogMatch('anything')

    expect(result).toBeNull()
  })

  // 4. Duplicate-title tie-break picks the most recently published entry
  it('breaks a duplicate-title score tie by picking the most recently published entry', () => {
    const oldEntry = makeEntry('b0001old', "Woman's Hour", '2020-01-01T00:00:00Z')
    const newEntry = makeEntry('b0002new', "Woman's Hour", '2024-06-01T00:00:00Z')

    setCatalogCache(new Map([
      ['b0001old', oldEntry],
      ['b0002new', newEntry],
    ]))

    const result = catalogMatch("woman's hour")

    expect(result!.pid).toBe('b0002new')
  })

  // Documenting an accepted asymmetry with tier1Search, which DOES special-case
  // a raw PID (`/^b[0-9a-z]{7}$/`) and returns the entry directly. The probe is
  // only ever handed spoken utterance text, never a PID, so it goes through the
  // scorer like any other query — and a PID scores 0 against every title.
  it('does not special-case a raw PID query — it scores like any other text', () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))

    expect(catalogMatch('b006qykl')).toBeNull()
  })
})

// ── Route over the REAL catalogMatch ──────────────────────────────────────────
//
// catalogMatchRoute.test.ts mocks `catalogMatch` to pin the HTTP contract in
// isolation. That alone would still pass if the route and the real matcher
// disagreed about the body shape, so this block drives the registered route
// against the real function and a real seeded catalog — one test that fails if
// either half drifts.

describe('GET /catalog/match over the real catalog', () => {
  async function buildApp() {
    const app = Fastify()
    registerCatalogMatchRoute(app)
    await app.ready()
    return app
  }

  it('serves the real match body for a catalog title', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=in%20our%20time' })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ pid: 'b006qykl', title: 'In Our Time', score: 1 })
    expect(fetchStub).not.toHaveBeenCalled()
  })

  it('serves a null body for a query no catalog title matches', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=billie%20eilish' })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toBeNull()
    expect(fetchStub).not.toHaveBeenCalled()
  })
})
