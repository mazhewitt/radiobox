/**
 * Unit tests for the merged Tier 1 + Tier 3 candidate path.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import type { Page } from 'playwright'

// ── Mocks ──────────────────────────────────────────────────────────────────────

vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(async () => []),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

// ── Imports after mocks ────────────────────────────────────────────────────────
//
// NOTE: mergedSearch imports the REAL `scoreTitle` from candidatePick.js, so
// these tests drive it with genuine fixture titles rather than a stubbed score.
// (An earlier version mocked scoreTitle via resolveRoute.js — an inert mock,
// since mergedSearch never imported from there; that dead mock has been removed.)

import { mergedAudioSearch, setCatalogCache } from '../../src/mergedSearch.js'
import { scoreTitle } from '../../src/resolver/candidatePick.js'
import { searchCandidates } from '../../src/resolver/vpidExtraction.js'
import { phoneticEncode, type CatalogEntry } from '../../src/catalog/directory.js'

// Dummy page — Tier 1 search doesn't use the Page at all.
const mockPage = {} as Page

// ── Network isolation ─────────────────────────────────────────────────────────
//
// mergedSearch's probeBrandRssFeeds() issues a real fetch() HEAD for every
// Tier 3 /sounds/brand/<id> candidate not already in Tier 1. Left unstubbed,
// that's real network I/O in a unit test — flaky and slow (see
// .scratch/search-improvements/09-mergedsearch-test-flake.md). This file-level
// hook stubs `global.fetch` to resolve a 404 ("no RSS feed") by default for
// EVERY test in this file, so any candidate that isn't explicitly testing RSS
// promotion behaves exactly as it did before (probed, not promoted, stays
// tier3) without ever touching the network. Individual tests/describes may
// still override the stub (e.g. the "RSS probe at merge" block below uses
// `mockResolvedValueOnce`/`mockRejectedValueOnce` on top of it).
const RSS_BASE_URL = (process.env.RADIOBOX_RSS_BASE_URL ?? 'https://podcasts.files.bbci.co.uk').replace(/\/$/, '')

let fetchStub: ReturnType<typeof vi.spyOn>

beforeEach(() => {
  fetchStub = vi.spyOn(global, 'fetch').mockResolvedValue(new Response('', { status: 404 }))
})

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

// ── Tests ──────────────────────────────────────────────────────────────────────

describe('mergedAudioSearch', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    // Default: Tier 3 returns nothing
    vi.mocked(searchCandidates).mockResolvedValue([])
    // Default: empty catalog
    setCatalogCache(new Map())
  })

  // 9.1 ─── Short-circuit: Tier 1 returns single high-confidence candidate
  it('9.1 short-circuits on a single high-confidence Tier 1 hit', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    // Real scoreTitle('in our time', 'In Our Time') === 1.0 → above HIGH_CONFIDENCE (0.9)

    const result = await mergedAudioSearch(mockPage, 'in our time')

    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.candidates).toHaveLength(1)
    expect(result.candidates[0]).toMatchObject({
      programme_id: 'b006qykl',
      title: 'In Our Time',
      source: 'tier1',
    })
    expect(result.shortCircuitedTier3).toBe(true)
    expect(result.chosenProgrammeId).toBe('b006qykl')
    expect(result.tier1Count).toBe(1)
    // Tier 3 count is 0 because we don't await the fire-and-forget leg
    expect(result.tier3Count).toBe(0)
  })

  // 9.2 ─── High-confidence cached entry short-circuits; tier1 candidate wins over any tier3
  it('9.2 high-confidence Tier 1 hit short-circuits; Tier 3 result is ignored', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    // Real scoreTitle('in our time', 'In Our Time') === 1.0 → above HIGH_CONFIDENCE

    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qykl', title: 'In Our Time - BBC Radio 4', href: '/sounds/brand/b006qykl' },
    ])

    const result = await mergedAudioSearch(mockPage, 'in our time')

    // Short-circuit fires; Tier 3 is never awaited
    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.shortCircuitedTier3).toBe(true)
    expect(result.candidates).toHaveLength(1)
    expect(result.candidates[0].programme_id).toBe('b006qykl')
    expect(result.candidates[0].source).toBe('tier1')
    expect(result.tier1Count).toBe(1)
    expect(result.tier3Count).toBe(0) // never awaited
  })

  // 9.3 ─── Non-catalog brand: Tier 1 empty, Tier 3 returns results — NOT a 404
  it('9.3 returns Tier 3 candidates for non-catalog brand without erroring', async () => {
    setCatalogCache(new Map()) // no cache entries

    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b000aaa', title: 'Saturday Kitchen', href: '/sounds/play/b000aaa' },
      { programme_id: 'b000bbb', title: 'Saturday Kitchen Live', href: '/sounds/play/b000bbb' },
    ])

    const result = await mergedAudioSearch(mockPage, 'saturday kitchen')

    expect(result.rankPathPre).toBe('merged')
    expect(result.tier1Count).toBe(0)
    expect(result.tier3Count).toBe(2)
    expect(result.candidates).toHaveLength(2)
    expect(result.candidates.every(c => c.source === 'tier3')).toBe(true)
    expect(result.shortCircuitedTier3).toBe(false)
  })

  // A one-token query that is a strict SUBSET of a catalog title must not
  // short-circuit: "today" (the Radio 4 programme, absent from the directory)
  // token-matches "Farming Today" at 0.99 recall, but the title has an
  // uncovered distinctive token. Short-circuiting here hijacks the show AND
  // suppresses the Tier 3 search that finds the real "Today". The subset match
  // may still appear in the merged set for the ranker to weigh.
  it('subset title match does not short-circuit — "today" vs "Farming Today" falls through to merged', async () => {
    setCatalogCache(new Map([['b006qj8q', makeEntry('b006qj8q', 'Farming Today')]]))
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qj9z', title: 'Today', href: '/sounds/brand/b006qj9z' },
    ])

    const result = await mergedAudioSearch(mockPage, 'today')

    expect(result.rankPathPre).toBe('merged')
    expect(result.shortCircuitedTier3).toBe(false)
    expect(result.candidates.map(c => c.programme_id)).toContain('b006qj9z')
  })

  // Regression: when the LLM ranker is unavailable, the orchestrator's
  // fallback_deterministic path blindly plays candidates[0]. Tier 1 used to
  // always be spliced in first regardless of relevance, so the spurious
  // "today" ⊂ "Farming Today" subset match (tier1) outranked the genuine
  // "Today" brand (tier3) purely by merge position — live incident
  // 2026-07-11: "the today programme" played Farming Today.
  it('ranks the genuine Tier 3 "Today" match ahead of the spurious Tier 1 "Farming Today" subset match', async () => {
    setCatalogCache(new Map([['b006qj8q', makeEntry('b006qj8q', 'Farming Today')]]))
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qj9z', title: 'Today', href: '/sounds/brand/b006qj9z' },
    ])

    const result = await mergedAudioSearch(mockPage, 'the today programme')

    const ids = result.candidates.map(c => c.programme_id)
    expect(ids.indexOf('b006qj9z')).toBeLessThan(ids.indexOf('b006qj8q'))
    expect(result.candidates[0].programme_id).toBe('b006qj9z')
  })

  // 4.3 ─── Cache-based Tier 1 returns correct entry for high-scoring brand
  it('4.3 tier1 leg returns the cached entry when brand title scores above HIGH_CONFIDENCE', async () => {
    setCatalogCache(new Map([
      ['b006qykl', makeEntry('b006qykl', 'In Our Time')],
      ['b006qnmr', makeEntry('b006qnmr', 'Desert Island Discs')],
    ]))
    // Real scoreTitle: 'in our time' hits 'In Our Time' (1.0), misses 'Desert Island Discs' (0)

    const result = await mergedAudioSearch(mockPage, 'in our time')

    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.candidates[0].programme_id).toBe('b006qykl')
    expect(result.candidates[0].title).toBe('In Our Time')
    expect(result.candidates[0].source).toBe('tier1')
  })
})

// ── 5.2 — RSS-probe-at-merge ──────────────────────────────────────────────────

describe('mergedAudioSearch — RSS probe at merge (task 5.2)', () => {
  let fetchSpy: ReturnType<typeof vi.spyOn>

  beforeEach(() => {
    vi.clearAllMocks()
    setCatalogCache(new Map()) // empty catalog → Tier 1 empty → merge path
    vi.mocked(searchCandidates).mockResolvedValue([])
  })

  afterEach(() => {
    vi.restoreAllMocks()
  })

  it('5.2a: promotes /sounds/brand/<id> Tier 3 candidate to tier1 when RSS probe returns 200', async () => {
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b01klvhq', title: 'The Kitchen Cabinet', href: '/sounds/brand/b01klvhq' },
    ])

    fetchSpy = vi.spyOn(global, 'fetch').mockResolvedValueOnce(new Response('', { status: 200 }))

    const result = await mergedAudioSearch(mockPage, 'the kitchen cabinet')

    expect(result.tier3BrandsProbed).toBe(1)
    expect(result.tier3BrandsPromoted).toBe(1)
    expect(result.candidates[0].source).toBe('tier1')
    expect(result.candidates[0].programme_id).toBe('b01klvhq')
  })

  it('5.2b: leaves /sounds/brand/<id> candidate as tier3 when RSS probe returns 404', async () => {
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qskw', title: 'PM', href: '/sounds/brand/b006qskw' },
    ])

    fetchSpy = vi.spyOn(global, 'fetch').mockResolvedValueOnce(new Response('', { status: 404 }))

    const result = await mergedAudioSearch(mockPage, 'pm')

    expect(result.tier3BrandsProbed).toBe(1)
    expect(result.tier3BrandsPromoted).toBe(0)
    expect(result.candidates[0].source).toBe('tier3')
  })

  it('5.2c: does NOT probe /sounds/play/<id> candidates regardless of RSS response', async () => {
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qskw', title: 'PM episode', href: '/sounds/play/m002vycq' },
    ])

    fetchSpy = vi.spyOn(global, 'fetch').mockResolvedValueOnce(new Response('', { status: 200 }))

    const result = await mergedAudioSearch(mockPage, 'pm')

    // No probe issued — fetch should not have been called
    expect(fetchSpy).not.toHaveBeenCalled()
    expect(result.tier3BrandsProbed).toBe(0)
    expect(result.tier3BrandsPromoted).toBe(0)
    expect(result.candidates[0].source).toBe('tier3')
  })

  it('5.2d: short-circuit on high-confidence Tier 1 hit means no Tier 3 probe runs at all', async () => {
    // When tier1 short-circuits, we never await tier3 → no RSS probes happen
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    // Real scoreTitle('in our time', 'In Our Time') === 1.0 → short-circuit

    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qykl', title: 'In Our Time', href: '/sounds/brand/b006qykl' },
    ])

    fetchSpy = vi.spyOn(global, 'fetch').mockResolvedValueOnce(new Response('', { status: 200 }))

    const result = await mergedAudioSearch(mockPage, 'in our time')

    // Short-circuit fires → Tier 3 not awaited → no RSS HEAD probe
    expect(fetchSpy).not.toHaveBeenCalled()
    expect(result.tier3BrandsProbed).toBe(0)
    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.candidates[0].source).toBe('tier1')
  })

  it('5.2e: probe failure (timeout/network error) leaves candidate as tier3', async () => {
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qskw', title: 'PM', href: '/sounds/brand/b006qskw' },
    ])

    fetchSpy = vi.spyOn(global, 'fetch').mockRejectedValueOnce(new Error('AbortError'))

    const result = await mergedAudioSearch(mockPage, 'pm')

    expect(result.tier3BrandsProbed).toBe(1)
    expect(result.tier3BrandsPromoted).toBe(0)
    expect(result.candidates[0].source).toBe('tier3')
  })
})

// ── 3.2 — Duplicate-title tie-break on freshness ───────────────────────────────
// These exercise the REAL scoreTitle + REAL phoneticEncode.

describe('mergedAudioSearch — duplicate-title tie-break (task 3.2)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(searchCandidates).mockResolvedValue([])
  })

  it('3.2: on equal title scores, returns the entry with the most recent last_publish_date', async () => {
    // The More or Less duplicate pair: p02nrss1 is the fresher edition.
    const fresh = makeEntry('p02nrss1', 'More or Less', '2026-07-01T09:00:00+0100')
    const stale = makeEntry('b006qshd', 'More or Less', '2025-09-27T06:00:00+0100')

    // Insert stale first so a naive "first wins" would pick the wrong one.
    setCatalogCache(new Map([
      ['b006qshd', stale],
      ['p02nrss1', fresh],
    ]))

    const result = await mergedAudioSearch(mockPage, 'more or less')

    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.candidates[0].programme_id).toBe('p02nrss1')
  })

  it('3.2: tie-break is order-independent (fresher inserted first still wins)', async () => {
    const fresh = makeEntry('p02nrss1', 'More or Less', '2026-07-01T09:00:00+0100')
    const stale = makeEntry('b006qshd', 'More or Less', '2025-09-27T06:00:00+0100')

    setCatalogCache(new Map([
      ['p02nrss1', fresh],
      ['b006qshd', stale],
    ]))

    const result = await mergedAudioSearch(mockPage, 'more or less')

    expect(result.candidates[0].programme_id).toBe('p02nrss1')
  })
})

// ── 4.3 — Phonetic assist ──────────────────────────────────────────────────────

describe('mergedAudioSearch — phonetic assist (task 4.3)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(searchCandidates).mockResolvedValue([])
  })

  it('4.3: a misheard "moral less" surfaces More or Less as a below-threshold candidate', async () => {
    setCatalogCache(new Map([
      ['p02nrss1', makeEntry('p02nrss1', 'More or Less', '2026-07-01T09:00:00+0100')],
      ['b006qykl', makeEntry('b006qykl', 'In Our Time', '2026-07-02T09:00:00+0100')],
    ]))

    const result = await mergedAudioSearch(mockPage, 'moral less')

    // Token overlap is below HIGH_CONFIDENCE, so this must NOT short-circuit …
    expect(result.rankPathPre).toBe('merged')
    expect(result.shortCircuitedTier3).toBe(false)
    // … but the phonetic pass still contributes More or Less to the merged set.
    expect(result.candidates.some(c => c.programme_id === 'p02nrss1')).toBe(true)
  })

  it('4.3: a phonetic-only match never short-circuits Tier 3', async () => {
    setCatalogCache(new Map([
      ['p02nrss1', makeEntry('p02nrss1', 'More or Less', '2026-07-01T09:00:00+0100')],
    ]))

    const result = await mergedAudioSearch(mockPage, 'moral less')

    expect(result.rankPathPre).not.toBe('catalog_short_circuit')
    expect(result.shortCircuitedTier3).toBe(false)
  })

  it('4.3: a short generic utterance ("pam") does NOT phonetic-match a short-code show ("PM")', async () => {
    // "pm", "pam", "pom" all encode to the 2-char "PM"; the min-code-length gate
    // must keep such short codes out of the phonetic pass so "pam" surfaces no
    // Tier 1 candidate (it neither token-matches nor phonetic-matches "PM").
    setCatalogCache(new Map([
      ['b006qskw', makeEntry('b006qskw', 'PM', '2026-07-01T18:00:00+0100')],
    ]))

    const result = await mergedAudioSearch(mockPage, 'pam')

    expect(result.rankPathPre).toBe('merged')
    expect(result.tier1Count).toBe(0)
    expect(result.candidates.some(c => c.programme_id === 'b006qskw')).toBe(false)
  })

  it('4.3: an exact title still wins (short-circuits) over a phonetic collision', async () => {
    setCatalogCache(new Map([
      ['p02nrss1', makeEntry('p02nrss1', 'More or Less', '2026-07-01T09:00:00+0100')],
      ['b006qykl', makeEntry('b006qykl', 'In Our Time', '2026-07-02T09:00:00+0100')],
    ]))

    // Exact title match goes through the token pass and short-circuits before
    // the phonetic pass ever runs.
    const result = await mergedAudioSearch(mockPage, 'more or less')

    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.candidates[0].programme_id).toBe('p02nrss1')
    expect(result.candidates[0].title).toBe('More or Less')
  })
})

// ── Mixed-script / single-token regression (unify-candidate-scoring) ──────────
// Live incident 2026-07-12: "play the fit programme" (ASR mishear of "the food
// programme") auto-played "FIT ज़िंदगी" via catalog_short_circuit at score 1.0.
// ASCII-only normalisation deleted the Devanagari half of the title, turning a
// half-match into an "exact" match; stop-word stripping had already collapsed
// the query to the single token "fit".

describe('mergedAudioSearch — mixed-script title must not short-circuit on its Latin token', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(searchCandidates).mockResolvedValue([])
  })

  it('"the fit programme" vs "FIT ज़िंदगी" falls through to merged below HIGH_CONFIDENCE', async () => {
    setCatalogCache(new Map([['p0f2wxyz', makeEntry('p0f2wxyz', 'FIT ज़िंदगी', '2026-07-01T09:00:00+0100')]]))

    const result = await mergedAudioSearch(mockPage, 'the fit programme')

    // The Devanagari token survives normalisation, so the symmetric score is
    // min(1/1, 1/2) = 0.5 — below the auto-play band.
    expect(result.rankPathPre).toBe('merged')
    expect(result.shortCircuitedTier3).toBe(false)
    // The candidate still reaches the merged set (the LLM ranker decides) …
    const fit = result.candidates.find(c => c.programme_id === 'p0f2wxyz')
    expect(fit).toBeDefined()
    // … carrying a canonical score below the short-circuit band.
    expect(fit!.score).toBeLessThan(0.9)
  })

  it('a single-token query cannot reach the auto-play band against a multi-token title', async () => {
    setCatalogCache(new Map([['b006qj8q', makeEntry('b006qj8q', 'Farming Today')]]))

    const result = await mergedAudioSearch(mockPage, 'today')

    expect(result.rankPathPre).toBe('merged')
    expect(result.shortCircuitedTier3).toBe(false)
  })

  it('single-token exact match "pm" → "PM" still short-circuits', async () => {
    setCatalogCache(new Map([['b006qskw', makeEntry('b006qskw', 'PM')]]))

    const result = await mergedAudioSearch(mockPage, 'pm')

    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.candidates[0].programme_id).toBe('b006qskw')
  })
})

// ── Candidate payload carries the canonical score (unify-candidate-scoring) ───

describe('mergedAudioSearch — candidates carry the canonical score', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(searchCandidates).mockResolvedValue([])
  })

  it('every merged candidate carries score = scoreTitle(query, title), in [0, 1]', async () => {
    setCatalogCache(new Map([['b006qj8q', makeEntry('b006qj8q', 'Farming Today')]]))
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qj9z', title: 'Today', href: '/sounds/brand/b006qj9z' },
    ])

    const result = await mergedAudioSearch(mockPage, 'today')

    expect(result.candidates.length).toBeGreaterThan(0)
    for (const c of result.candidates) {
      expect(c.score).toBe(scoreTitle('today', c.title))
      expect(c.score).toBeGreaterThanOrEqual(0)
      expect(c.score).toBeLessThanOrEqual(1)
    }
  })

  it('a short-circuited candidate carries its gate score', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))

    const result = await mergedAudioSearch(mockPage, 'in our time')

    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.candidates[0].score).toBe(1)
  })
})

// ── Network isolation regression guard ──────────────────────────────────────
//
// Pins the file-level fetch stub above: a merged-path search with a
// /sounds/brand/<id> Tier 3 candidate must issue its RSS probe through the
// stub, not real fetch. If a future change reintroduces unstubbed network I/O
// here, this fails fast on the assertion below instead of flaking as an
// opaque 5s test timeout.

describe('mergedAudioSearch — RSS probe never touches the real network (regression guard)', () => {
  beforeEach(() => {
    setCatalogCache(new Map())
    vi.mocked(searchCandidates).mockResolvedValue([])
  })

  it('probes a /sounds/brand/<id> Tier 3 candidate through the file-level fetch stub', async () => {
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b01klvhq', title: 'The Kitchen Cabinet', href: '/sounds/brand/b01klvhq' },
    ])

    await mergedAudioSearch(mockPage, 'the kitchen cabinet')

    expect(fetchStub).toHaveBeenCalledWith(
      `${RSS_BASE_URL}/b01klvhq.rss`,
      expect.objectContaining({ method: 'HEAD' }),
    )
  })
})

// ── 3.4 — Tier 1 scan latency over a ~1,000-entry corpus ───────────────────────

describe('mergedAudioSearch — Tier 1 scan latency (task 3.4)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(searchCandidates).mockResolvedValue([])
  })

  it('3.4: a linear scan (token + phonetic) over ~1,000 entries stays trivial', async () => {
    const big = new Map<string, CatalogEntry>()
    for (let i = 0; i < 1_000; i++) {
      const pid = `b${String(i).padStart(7, '0')}`
      big.set(pid, makeEntry(pid, `Synthetic Programme Number ${i}`, '2026-01-01T00:00:00+0000'))
    }
    setCatalogCache(big)

    // A name that matches nothing forces BOTH the token scan and the phonetic
    // scan over the full corpus — the worst case for Tier 1 latency.
    const start = performance.now()
    await mergedAudioSearch(mockPage, 'zxqwv nonexistent brand name')
    const elapsed = performance.now() - start

    // The existing search budget is measured in whole seconds; a pure in-memory
    // scan of 1,000 short strings must be a small fraction of that.
    expect(elapsed).toBeLessThan(250)
  })
})

// ── 2.6 (provider-routing-index-probe) — raw-PID passthrough widened to b/m/p ──

describe('mergedAudioSearch — raw PID passthrough accepts b/m/p prefixes (task 2.6)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(searchCandidates).mockResolvedValue([])
    // Deterministic baseline: none of these PIDs are in the catalog unless a
    // test explicitly seeds one (see the "in-catalog" case below).
    setCatalogCache(new Map())
  })

  it('2.6: a p-prefixed brand PID not in the catalog (e.g. BBC News) passes through as a tier3 candidate', async () => {
    // Regression for the blocker found in review: BBC News (`p002vsmz`) has
    // no podcast RSS feed, so this must NOT come back tagged `source:
    // 'tier1'` (that would send it to `resolveTier1Rss`, which 404s with no
    // fallback and fails the whole turn) — it must carry `source: 'tier3'`
    // so the cascade takes the browser brand path instead.
    const result = await mergedAudioSearch(mockPage, 'p002vsmz')
    expect(result.chosenProgrammeId).toBe('p002vsmz')
    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.candidates).toEqual([
      expect.objectContaining({
        programme_id: 'p002vsmz',
        href: '/sounds/brand/p002vsmz',
        source: 'tier3',
        score: 1,
      }),
    ])
  })

  it('2.6: an m-prefixed episode PID not in the catalog passes through as a tier3 candidate', async () => {
    const result = await mergedAudioSearch(mockPage, 'm002bl0x')
    expect(result.chosenProgrammeId).toBe('m002bl0x')
    expect(result.candidates).toEqual([
      expect.objectContaining({
        programme_id: 'm002bl0x',
        href: '/sounds/brand/m002bl0x',
        source: 'tier3',
        score: 1,
      }),
    ])
  })

  it('2.6: a b-prefixed PID not in the catalog also passes through as a tier3 candidate (e.g. PM, b006qskw — same latent bug, same fix)', async () => {
    const result = await mergedAudioSearch(mockPage, 'b006qskw')
    expect(result.chosenProgrammeId).toBe('b006qskw')
    expect(result.candidates).toEqual([
      expect.objectContaining({
        programme_id: 'b006qskw',
        href: '/sounds/brand/b006qskw',
        source: 'tier3',
        score: 1,
      }),
    ])
  })

  it('2.6: a PID that IS in the catalog still passes through as a tier1 candidate (has a real RSS feed)', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    const result = await mergedAudioSearch(mockPage, 'b006qykl')
    expect(result.chosenProgrammeId).toBe('b006qykl')
    expect(result.candidates).toEqual([
      expect.objectContaining({
        programme_id: 'b006qykl',
        source: 'tier1',
        score: 1,
      }),
    ])
    // Telemetry regression guard (review pass 2): a genuine catalog hit's
    // tier1Count/tier3Count must be UNCHANGED by the not-in-catalog fix
    // below — this is the "hit" scenario `content-resolution`'s catalog
    // short-circuit observability requirement pins (`tier1_count`, a real
    // win).
    expect(result.tier1Count).toBe(1)
    expect(result.tier3Count).toBe(0)
    expect(result.shortCircuitedTier3).toBe(true)
  })

  // Telemetry regression (review pass 2): mergedAudioSearch's short-circuit
  // branch used to report `tier1Count: 1` / `tier3Count: 0` for EVERY
  // single-candidate short-circuit, including a not-in-catalog PID — even
  // though that candidate carries `source: 'tier3'` and resolves via the
  // browser brand path, not RSS. `resolver/src/resolver/searchAudio.ts`
  // logs these counts verbatim, and `resolver/src/resolver/index.ts`
  // derives the `resolver.tier1` span's win/miss outcome from
  // `tier1Count > 0` alone — so a catalog MISS was being recorded with the
  // exact same telemetry signature as a catalog HIT, overstating how often
  // the curated catalog actually earns its keep (the whole point of
  // `content-resolution`'s "catalog short-circuit observability"
  // requirement). The counts must instead follow the candidate's actual
  // `source`.
  it('2.6: a not-in-catalog PID short-circuit reports source-consistent counts (tier3, not tier1)', async () => {
    const result = await mergedAudioSearch(mockPage, 'p002vsmz')
    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.shortCircuitedTier3).toBe(true)
    expect(result.candidates[0].source).toBe('tier3')
    expect(result.tier1Count).toBe(0)
    expect(result.tier3Count).toBe(1)
  })

  // Widening `^b[0-9a-z]{7}$` to `^[bmp][0-9a-z]{7}$` moves exactly one edge:
  // the set of allowed first characters (b → b/m/p). These two cases pin
  // that boundary — a wrong-prefix 8-char string, and a too-short string
  // that would otherwise be PID-shaped — so neither is swept into the raw
  // passthrough.
  it('2.6: an 8-char string with a prefix outside b/m/p is not treated as a PID', async () => {
    setCatalogCache(new Map())
    const result = await mergedAudioSearch(mockPage, 'x006qskw')
    expect(result.chosenProgrammeId).not.toBe('x006qskw')
    expect(result.rankPathPre).toBe('merged')
  })

  it('2.6: a 7-char (too-short) b-prefixed string is not treated as a PID', async () => {
    setCatalogCache(new Map())
    const result = await mergedAudioSearch(mockPage, 'b006qsk')
    expect(result.chosenProgrammeId).not.toBe('b006qsk')
    expect(result.rankPathPre).toBe('merged')
  })

  it('2.6: non-PID free text is still scored as a title, not swept into the passthrough', async () => {
    setCatalogCache(new Map())
    const result = await mergedAudioSearch(mockPage, 'billie eilish')
    expect(result.chosenProgrammeId).toBeNull()
    expect(result.rankPathPre).toBe('merged')
  })
})
