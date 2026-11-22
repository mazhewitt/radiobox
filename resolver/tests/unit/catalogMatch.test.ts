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
import { setCatalogCache, setProgrammesIndex, catalogMatch } from '../../src/mergedSearch.js'
import type { ProgrammesIndexEntry } from '../../src/catalog/programmesIndex.js'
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

function makeIndexEntry(
  pid: string,
  title: string,
  kind: 'brand' | 'series' = 'brand',
  firstBroadcastDate = '',
): ProgrammesIndexEntry {
  return {
    programme_id: pid,
    title,
    kind,
    network_id: 'radio4',
    first_broadcast_date: firstBroadcastDate,
    title_phonetic: phoneticEncode(title),
  }
}

function indexMap(...entries: ProgrammesIndexEntry[]): Map<string, ProgrammesIndexEntry> {
  return new Map(entries.map(e => [e.programme_id, e]))
}

describe('catalogMatch', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    setProgrammesIndex(new Map())
  })

  // 1. Exact catalog title match returns the entry with a valid score
  // spec: content-resolution-service/a-catalog-title-returns-a-scored-match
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
  // spec: content-resolution-service/duplicate-titles-resolve-to-the-freshest-edition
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

// ── search-improvements/11 unit 2: the probe also scores the programmes index ──
//
// The 2026-11-12 finding: same scorer, different corpora. "the world at one"
// scored "World War One" 0.667 because b006qptc lives only in the /programmes
// index. Both corpora are scored separately (never merged) and the best wins;
// `source` names the corpus the winner came from.

describe('catalogMatch over the directory AND the programmes index', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    setProgrammesIndex(new Map())
  })

  it('finds an index-only title with source programmes_index at score >= 0.9', () => {
    setCatalogCache(new Map([['p0wwone1', makeEntry('p0wwone1', 'World War One')]]))
    setProgrammesIndex(indexMap(makeIndexEntry('b006qptc', 'World at One')))

    const result = catalogMatch('the world at one')

    expect(result).toMatchObject({ pid: 'b006qptc', title: 'World at One', source: 'programmes_index' })
    expect(result!.score).toBeGreaterThanOrEqual(0.9)
  })

  it('a directory-only title still returns source directory', () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    setProgrammesIndex(indexMap(makeIndexEntry('b006qptc', 'World at One')))

    expect(catalogMatch('in our time')).toEqual({
      pid: 'b006qykl', title: 'In Our Time', score: 1, source: 'directory',
    })
  })

  it('a nonsense query against both corpora returns null', () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    setProgrammesIndex(indexMap(makeIndexEntry('b006qptc', 'World at One')))

    expect(catalogMatch('zxqv blorp')).toBeNull()
  })

  it('an equal score across corpora goes to the directory (RSS-playable) entry', () => {
    setCatalogCache(new Map([['b006qj8q', makeEntry('b006qj8q', 'Farming Today')]]))
    setProgrammesIndex(indexMap(makeIndexEntry('b0zzzzzz', 'Farming Today')))

    expect(catalogMatch('farming today')).toMatchObject({ pid: 'b006qj8q', source: 'directory' })
  })

  it('a strictly better index score beats a weaker directory score', () => {
    setCatalogCache(new Map([['p0wwone1', makeEntry('p0wwone1', 'World War One')]]))
    setProgrammesIndex(indexMap(makeIndexEntry('b006qptc', 'World at One')))

    expect(catalogMatch('world at one')!.source).toBe('programmes_index')
  })

  it('index ties resolve brand over series (the existing index tie-break)', () => {
    setCatalogCache(new Map())
    setProgrammesIndex(indexMap(
      makeIndexEntry('b0series', 'The News Quiz', 'series', '2024-01-01'),
      makeIndexEntry('b006qp6p', 'The News Quiz', 'brand', '1977-01-01'),
    ))

    expect(catalogMatch('the news quiz')).toMatchObject({ pid: 'b006qp6p', source: 'programmes_index' })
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

  // spec: content-resolution-service/a-catalog-title-returns-a-scored-match
  it('serves the real match body for a catalog title', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=in%20our%20time' })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ pid: 'b006qykl', title: 'In Our Time', score: 1, source: 'directory' })
    expect(fetchStub).not.toHaveBeenCalled()
  })

  // spec: content-resolution-service/a-non-programme-query-returns-null
  it('serves a null body for a query no catalog title matches', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    const app = await buildApp()

    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=billie%20eilish' })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toBeNull()
    expect(fetchStub).not.toHaveBeenCalled()
  })
})
