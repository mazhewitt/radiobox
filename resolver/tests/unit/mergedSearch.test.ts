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

import {
  mergedAudioSearch,
  setCatalogCache,
  setProgrammesIndex,
  catalogMatch,
} from '../../src/mergedSearch.js'
import { scoreTitle, PHONETIC_SCORE_CAP, SINGLE_TOKEN_CAP } from '../../src/resolver/candidatePick.js'
import { searchCandidates } from '../../src/resolver/vpidExtraction.js'
import { phoneticEncode, type CatalogEntry } from '../../src/catalog/directory.js'
import type { ProgrammesIndexEntry } from '../../src/catalog/programmesIndex.js'
import { BRAND_HREF_RE } from '../../src/soundsHref.js'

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
  // The programmes index is module state, like the catalog cache. Reset it for
  // EVERY test so (a) an index-leg test can never leak into an unrelated suite
  // and (b) every pre-existing test in this file runs with an empty index —
  // which is itself the "default path unchanged" guarantee of task 4.2, applied
  // to the whole file rather than to one bespoke assertion.
  setProgrammesIndex(new Map())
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
  // spec: podcasts/play-in-our-time-routes-to-this-capability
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

  // spec: content-resolution/network-proxy-failure-triggers-fallback
  it('a failing Tier 3 search counts as zero candidates, keeps Tier 1, and carries the reason', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    vi.mocked(searchCandidates).mockRejectedValueOnce(new Error('net::ERR_PROXY_CONNECTION_FAILED'))

    // Below the short-circuit threshold, so the merge awaits Tier 3.
    const result = await mergedAudioSearch(mockPage, 'our time')

    expect(result.rankPathPre).toBe('merged')
    expect(result.tier3Count).toBe(0)
    expect(result.candidates.map(c => c.programme_id)).toContain('b006qykl')
    expect(result.tier3Failure).toBe('net::ERR_PROXY_CONNECTION_FAILED')
  })

  it('a succeeding Tier 3 search carries no failure reason', async () => {
    const result = await mergedAudioSearch(mockPage, 'saturday kitchen')
    expect(result).not.toHaveProperty('tier3Failure')
  })

  // 9.3 ─── Non-catalog brand: Tier 1 empty, Tier 3 returns results — NOT a 404
  // spec: podcasts/curated-catalog-miss-does-not-404
  // spec: podcasts/heard-name-does-not-match-any-catalog-title-strongly-enough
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
  // fallback_no_opinion path blindly plays candidates[0]. Tier 1 used to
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

  // spec: podcasts/heard-name-matches-a-directory-title-strongly-enough-to-short-circuit
  // spec: podcasts/duplicate-titles-tie-break-on-freshness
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

  // spec: podcasts/phonetic-near-miss-surfaces-a-candidate-without-short-circuiting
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

  // spec: speech-understanding/minor-transcription-variants-tolerated
  it('"Desert Island Disks" (mis-spelling) still resolves to the canonical Desert Island Discs programme ID', async () => {
    setCatalogCache(new Map([
      ['b006qnmr', makeEntry('b006qnmr', 'Desert Island Discs', '2026-07-01T09:00:00+0100')],
      ['b006qykl', makeEntry('b006qykl', 'In Our Time', '2026-07-02T09:00:00+0100')],
    ]))

    const result = await mergedAudioSearch(mockPage, 'Desert Island Disks')

    expect(result.candidates[0]?.programme_id).toBe('b006qnmr')
    expect(result.candidates[0]?.title).toBe('Desert Island Discs')
    expect(result.candidates.some(c => c.programme_id === 'b006qykl')).toBe(false)
    // The variant shares 3 of 4 words with the canonical title, so it resolves
    // as a genuine token match (not a sound-alike guess): `phonetic: false`
    // and the uncapped token score. The phonetic assist would find the same
    // programme but is deduped behind the token candidate, so it is not what
    // resolves this variant.
    expect(result.candidates[0]?.phonetic).toBe(false)
    expect(result.candidates[0]?.source).toBe('tier1')
    expect(result.candidates[0]?.score).toBe(scoreTitle('Desert Island Disks', 'Desert Island Discs'))
    expect(result.candidates).toHaveLength(1)
  })

  // spec: podcasts/phonetic-near-miss-surfaces-a-candidate-without-short-circuiting
  it('4.3: a phonetic-only match never short-circuits Tier 3', async () => {
    setCatalogCache(new Map([
      ['p02nrss1', makeEntry('p02nrss1', 'More or Less', '2026-07-01T09:00:00+0100')],
    ]))

    const result = await mergedAudioSearch(mockPage, 'moral less')

    expect(result.rankPathPre).not.toBe('catalog_short_circuit')
    expect(result.shortCircuitedTier3).toBe(false)
  })

  // spec: podcasts/heard-name-does-not-match-any-catalog-title-strongly-enough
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

  // spec: podcasts/heard-name-matches-a-directory-title-strongly-enough-to-short-circuit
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

  // spec: content-resolution/mixed-script-title-cannot-be-auto-played-on-its-latin-token-alone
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

  // spec: content-resolution/single-token-exact-match-keeps-working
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

  // spec: podcasts/a-b-m-or-p-prefixed-pid-is-recognised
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

  // spec: podcasts/a-b-m-or-p-prefixed-pid-is-recognised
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

  // spec: podcasts/a-canonical-pid-is-accepted-as-a-name
  // spec: podcasts/a-b-m-or-p-prefixed-pid-is-recognised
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

  // spec: podcasts/a-canonical-pid-is-accepted-as-a-name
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

// ── 4.1-4.3 (sounds-programmes-index) — the programmes-index lookup leg ───────
//
// These live in this file rather than a sibling because every one of them needs
// the file-level `searchCandidates` module mock, the `global.fetch` RSS-probe
// stub and the shared `makeEntry` helper; a sibling file would have to duplicate
// all three, and the index leg is only observable THROUGH `mergedAudioSearch`.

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

/**
 * A map that counts scans of itself. The index leg is module-private and its
 * only way into the map is `values()`, so this is the observable that
 * distinguishes "never called" from "called and its result discarded" — the
 * `programmesIndexCount: 0` assertion is satisfied by both.
 */
class CountingIndexMap extends Map<string, ProgrammesIndexEntry> {
  scans = 0
  override values() {
    this.scans++
    return super.values()
  }
}

describe('mergedAudioSearch — programmes index leg (tasks 4.1-4.3)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(searchCandidates).mockResolvedValue([])
    setCatalogCache(new Map())
  })

  // 4.1 — both kinds emit the brand href and the tier3 source.
  it('4.1: a brand entry absent from the directory yields a tier3 /sounds/brand/<pid> candidate', async () => {
    setProgrammesIndex(indexMap(makeIndexEntry('b006qptc', 'The World at One')))

    const result = await mergedAudioSearch(mockPage, 'the world at one')

    expect(result.rankPathPre).toBe('merged')
    expect(result.candidates).toHaveLength(1)
    expect(result.candidates[0]).toMatchObject({
      programme_id: 'b006qptc',
      title: 'The World at One',
      href: '/sounds/brand/b006qptc',
      source: 'tier3',
    })
  })

  it('4.1: a SERIES entry also yields /sounds/brand/<pid>, never /sounds/series/<pid>', async () => {
    setProgrammesIndex(indexMap(makeIndexEntry('m000fp5h', 'The Californian Century', 'series')))

    const result = await mergedAudioSearch(mockPage, 'the californian century')

    expect(result.candidates).toHaveLength(1)
    expect(result.candidates[0].href).toBe('/sounds/brand/m000fp5h')
    expect(result.candidates[0].source).toBe('tier3')
  })

  // 4.1 — pin the failure mode rather than assume it: an href BRAND_HREF_RE
  // does not match is sent to the browser instead of brandEpisode.ts.
  it('4.1: the emitted href matches BRAND_HREF_RE (so brandEpisode.ts, not the browser, resolves it)', async () => {
    setProgrammesIndex(indexMap(
      makeIndexEntry('b006qptc', 'The World at One'),
      makeIndexEntry('m000fp5h', 'The Californian Century', 'series'),
    ))

    for (const query of ['the world at one', 'the californian century']) {
      const result = await mergedAudioSearch(mockPage, query)
      const c = result.candidates[0]
      expect(BRAND_HREF_RE.test(c.href)).toBe(true)
      expect(BRAND_HREF_RE.exec(c.href)![1]).toBe(c.programme_id)
    }
  })

  // 4.2 — the load-bearing exclusion. An index title scoring a perfect 1.0
  // must STILL take the merged path: unlike a raw PID (exact by construction),
  // an index hit is a fuzzy title match against a catalogue whose entries
  // resolve to a playable episode only ~95.7% of the time, so the Tier 3
  // search that could rescue the remainder must never be skipped.
  it('4.2: a 1.0-scoring index match does NOT short-circuit and still awaits Tier 3', async () => {
    setProgrammesIndex(indexMap(makeIndexEntry('b006qj9z', 'Today')))
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b0000zzz', title: 'Todayish', href: '/sounds/play/b0000zzz' },
    ])

    const result = await mergedAudioSearch(mockPage, 'today')

    expect(scoreTitle('today', 'Today')).toBe(1)
    expect(result.rankPathPre).toBe('merged')
    expect(result.shortCircuitedTier3).toBe(false)
    expect(result.chosenProgrammeId).toBeNull()
    // Tier 3 was awaited, not abandoned.
    expect(result.candidates.map(c => c.programme_id)).toContain('b0000zzz')
    expect(result.tier3Count).toBe(1)
  })

  // 4.2 — counting.
  it('4.2: index matches are excluded from tier1Count and counted in programmesIndexCount', async () => {
    setCatalogCache(new Map([['b006qj8q', makeEntry('b006qj8q', 'Farming Today')]]))
    setProgrammesIndex(indexMap(makeIndexEntry('b006qj9z', 'Today')))

    const result = await mergedAudioSearch(mockPage, 'the today programme')

    expect(result.tier1Count).toBe(1) // the directory's "Farming Today" ride-along
    expect(result.tier3Count).toBe(0) // the browser leg returned nothing
    expect(result.programmesIndexCount).toBe(1)
    expect(result.candidates.find(c => c.programme_id === 'b006qj9z')!.source).toBe('tier3')
  })

  it('4.2: the short-circuit early-return path reports programmesIndexCount 0', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    setProgrammesIndex(indexMap(makeIndexEntry('b006qj9z', 'In Our Time')))

    const result = await mergedAudioSearch(mockPage, 'in our time')

    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.programmesIndexCount).toBe(0)
    expect(result.candidates).toHaveLength(1)
    expect(result.candidates[0].programme_id).toBe('b006qykl')
  })

  // 4.2 / perf — the leg must not merely be excluded from the short-circuit's
  // RESULT, it must not RUN on that path at all: it is two linear scans over
  // ~5,265 entries (one Levenshtein-per-entry), and the short-circuit exists to
  // make exactly that path fast.
  it('4.2: the index leg is not scanned at all when the short-circuit fires', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    const counting = new CountingIndexMap([
      ['b006qj9z', makeIndexEntry('b006qj9z', 'Today')],
    ])
    setProgrammesIndex(counting)

    const result = await mergedAudioSearch(mockPage, 'in our time')

    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(counting.scans).toBe(0)
  })

  it('4.2: …and the same probe DOES observe the scan on the merged path', async () => {
    // Control for the test above: proves `scans` can detect the leg running,
    // so a 0 there is evidence of a skipped scan, not of a broken probe.
    setCatalogCache(new Map())
    const counting = new CountingIndexMap([
      ['b006qj9z', makeIndexEntry('b006qj9z', 'Today')],
    ])
    setProgrammesIndex(counting)

    const result = await mergedAudioSearch(mockPage, 'the today programme')

    expect(result.rankPathPre).toBe('merged')
    expect(counting.scans).toBeGreaterThan(0)
  })

  // 4.2 — the index is NOT written into catalogCache. Since
  // search-improvements/11 unit 2 `catalogMatch` scores BOTH corpora, so the
  // invariant is now observed through `source`: an index-only title comes back
  // labelled `programmes_index`, never `directory`.
  it('4.2: setProgrammesIndex does not write to the directory catalog', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))
    setProgrammesIndex(indexMap(
      makeIndexEntry('b006qj9z', 'Today'),
      makeIndexEntry('b006qptc', 'The World at One'),
    ))

    expect(catalogMatch('today')!.source).toBe('programmes_index')
    expect(catalogMatch('the world at one')!.source).toBe('programmes_index')
    expect(catalogMatch('in our time')).toMatchObject({ pid: 'b006qykl', source: 'directory' })
  })

  // D7 — merge order: the directory (RSS-playable) entry must win the PID
  // dedupe against the index's feedless duplicate.
  it('4.1: a PID in BOTH the directory and the index yields ONE candidate, the tier1 one', async () => {
    setCatalogCache(new Map([['b006qj8q', makeEntry('b006qj8q', 'Farming Today')]]))
    setProgrammesIndex(indexMap(makeIndexEntry('b006qj8q', 'Farming Today')))

    const result = await mergedAudioSearch(mockPage, 'today')

    const hits = result.candidates.filter(c => c.programme_id === 'b006qj8q')
    expect(hits).toHaveLength(1)
    expect(hits[0].source).toBe('tier1')
  })

  // D7 — a browser candidate PROMOTED to tier1 by the RSS probe must likewise
  // beat the index's feedless duplicate of the same PID, or the promotion is
  // silently undone.
  it('4.1: an RSS-promoted Tier 3 candidate beats the index duplicate of the same PID', async () => {
    setProgrammesIndex(indexMap(makeIndexEntry('b01klvhq', 'The Kitchen Cabinet')))
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b01klvhq', title: 'The Kitchen Cabinet', href: '/sounds/brand/b01klvhq' },
    ])
    vi.spyOn(global, 'fetch').mockResolvedValue(new Response('', { status: 200 }))

    const result = await mergedAudioSearch(mockPage, 'the kitchen cabinet')

    const hits = result.candidates.filter(c => c.programme_id === 'b01klvhq')
    expect(hits).toHaveLength(1)
    expect(hits[0].source).toBe('tier1')
  })

  // 4.3 / D4 — determinism must NOT depend on the map's insertion order.
  it('4.3: a genuine tie picks the same PID whichever order the index was built in', async () => {
    const a = makeIndexEntry('b000aaaa', 'Sunday Service')
    const b = makeIndexEntry('b000bbbb', 'Sunday Service')

    setProgrammesIndex(indexMap(a, b))
    const forwards = await mergedAudioSearch(mockPage, 'sunday service')

    setProgrammesIndex(indexMap(b, a))
    const backwards = await mergedAudioSearch(mockPage, 'sunday service')

    expect(forwards.candidates).toHaveLength(1)
    expect(backwards.candidates).toHaveLength(1)
    expect(forwards.candidates[0].programme_id).toBe('b000aaaa')
    expect(backwards.candidates[0].programme_id).toBe('b000aaaa')
  })

  // 4.3 — preferredOf really is consulted. Both cases put the LOSER first
  // lexicographically, so the PID tie-break alone would give the wrong answer.
  it('4.3: a brand beats a series on the same title (even with a later-sorting PID)', async () => {
    setProgrammesIndex(indexMap(
      makeIndexEntry('a0000001', 'Sunday Service', 'series'),
      makeIndexEntry('z0000001', 'Sunday Service', 'brand'),
    ))

    const result = await mergedAudioSearch(mockPage, 'sunday service')

    expect(result.candidates).toHaveLength(1)
    expect(result.candidates[0].programme_id).toBe('z0000001')
  })

  it('4.3: within a kind, the later first_broadcast_date wins', async () => {
    setProgrammesIndex(indexMap(
      makeIndexEntry('a0000002', 'Sunday Service', 'brand', '2001-01-01T00:00:00Z'),
      makeIndexEntry('z0000002', 'Sunday Service', 'brand', '2020-01-01T00:00:00Z'),
    ))

    const result = await mergedAudioSearch(mockPage, 'sunday service')

    expect(result.candidates).toHaveLength(1)
    expect(result.candidates[0].programme_id).toBe('z0000002')
  })

  // D3 — bounded contribution: at most one token match plus one phonetic
  // assist, exactly as the directory leg, over a much larger corpus.
  it('4.1: the phonetic assist works over the index and the leg contributes at most 1 + 1', async () => {
    setProgrammesIndex(indexMap(
      // "moralless" → MRLS; "moreorless" → MRRLS, distance 1 → phonetic assist.
      makeIndexEntry('p02nrss1', 'More or Less'),
      // Token match on "less" at 0.5, phonetically nowhere near MRLS.
      makeIndexEntry('b006qk11', 'Less Ordinary'),
      // Neither.
      makeIndexEntry('b000zzzz', 'Countdown'),
    ))

    const result = await mergedAudioSearch(mockPage, 'moral less')

    expect(result.programmesIndexCount).toBe(2)
    expect(result.candidates).toHaveLength(2)
    expect(result.candidates.map(c => c.programme_id).sort()).toEqual(['b006qk11', 'p02nrss1'])
  })

  // The most important guarantee: an empty index leaves the shipped merged
  // behaviour byte-identical.
  it('4.2: an empty index changes nothing about the existing merged result', async () => {
    setCatalogCache(new Map([['b006qj8q', makeEntry('b006qj8q', 'Farming Today')]]))
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qj9z', title: 'Today', href: '/sounds/brand/b006qj9z' },
    ])

    setProgrammesIndex(new Map())
    const result = await mergedAudioSearch(mockPage, 'the today programme')

    expect(result.rankPathPre).toBe('merged')
    expect(result.programmesIndexCount).toBe(0)
    expect(result.tier1Count).toBe(1)
    expect(result.tier3Count).toBe(1)
    expect(result.candidates.map(c => c.programme_id)).toEqual(['b006qj9z', 'b006qj8q'])
    expect(result.candidates[0].source).toBe('tier3')
  })
})

// ── Group 1 (resolution-verdict-and-confirm) — the `phonetic` flag ─────────────
//
// The flag records HOW a match was made — by sound, or by tokens — and it is the
// only thing that lets a downstream consumer tell a sound-alike apart from a real
// title match. Design D6 of `2026-07-07-catalog-from-podcast-directory` promised a
// sound-alike would never auto-play; the resolver already stops it short-circuiting
// (it scores below HIGH_CONFIDENCE) but nothing stopped it being PLAYED, because
// `toCandidate(phon.entry)` produced a candidate indistinguishable from a token
// match. This flag is that missing distinction. It is inert here by design: the
// resolver only marks; the orchestrator's play decision is unchanged in this group.
//
// The flag is set on BOTH lookup legs. It means "matched by sound", not "matched by
// sound in the directory" — and the programmes index is ~5x the directory's size, so
// a directory-only flag would leave the LARGER collision surface unprotected.

describe('mergedAudioSearch — the `phonetic` flag', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(searchCandidates).mockResolvedValue([])
    setCatalogCache(new Map())
    setProgrammesIndex(new Map())
  })

  const byId = (cands: readonly { programme_id: string }[], pid: string) =>
    cands.find(c => c.programme_id === pid)!

  // spec: podcasts/a-phonetic-contribution-is-distinguishable-from-a-token-match
  it('directory leg: the phonetic assist is flagged and the token match is not', async () => {
    setCatalogCache(new Map([
      // "moralless" → MRLS; "moreorless" → MRRLS, distance 1 → phonetic assist.
      ['p02nrss1', makeEntry('p02nrss1', 'More or Less')],
      // Token match on "less" at 0.5, phonetically nowhere near MRLS.
      ['b006qk11', makeEntry('b006qk11', 'Less Ordinary')],
    ]))

    const result = await mergedAudioSearch(mockPage, 'moral less')

    expect(byId(result.candidates, 'p02nrss1').phonetic).toBe(true)
    expect(byId(result.candidates, 'b006qk11').phonetic).toBe(false)
  })

  // spec: content-resolution/an-index-sourced-phonetic-hit-is-flagged-as-phonetic
  it('index leg: the phonetic assist is flagged and the token match is not', async () => {
    setProgrammesIndex(indexMap(
      makeIndexEntry('p02nrss1', 'More or Less'),
      makeIndexEntry('b006qk11', 'Less Ordinary'),
    ))

    const result = await mergedAudioSearch(mockPage, 'moral less')

    expect(byId(result.candidates, 'p02nrss1').phonetic).toBe(true)
    expect(byId(result.candidates, 'b006qk11').phonetic).toBe(false)
  })

  // Absent and `false` are different things over the wire: a consumer that has to
  // guess which one it received cannot enforce anything. So the field is PRESENT on
  // every candidate the merged path emits, on every route out of it.
  // spec: podcasts/a-phonetic-contribution-is-distinguishable-from-a-token-match
  it('every merged-path candidate carries a boolean `phonetic`, never undefined', async () => {
    setCatalogCache(new Map([['b006qj8q', makeEntry('b006qj8q', 'Farming Today')]]))
    setProgrammesIndex(indexMap(makeIndexEntry('b006qptc', 'World at One')))
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qj9z', title: 'Today', href: '/sounds/brand/b006qj9z' },
    ])

    const result = await mergedAudioSearch(mockPage, 'the today programme')

    expect(result.candidates.length).toBeGreaterThan(1)
    for (const c of result.candidates) {
      expect(typeof c.phonetic).toBe('boolean')
    }
  })

  it('a short-circuited catalog hit carries `phonetic: false`', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))

    const result = await mergedAudioSearch(mockPage, 'in our time')

    expect(result.rankPathPre).toBe('catalog_short_circuit')
    expect(result.candidates[0].phonetic).toBe(false)
  })

  it('a raw-PID passthrough carries `phonetic: false`, in and out of the catalog', async () => {
    setCatalogCache(new Map([['b006qykl', makeEntry('b006qykl', 'In Our Time')]]))

    const inCatalog = await mergedAudioSearch(mockPage, 'b006qykl')
    expect(inCatalog.candidates[0].phonetic).toBe(false)

    const notInCatalog = await mergedAudioSearch(mockPage, 'p002vsmz')
    expect(notInCatalog.candidates[0].phonetic).toBe(false)
  })

  // A browser-search result is a title match by construction — there is no phonetic
  // pass on the Tier 3 leg at all — so it must read `false`, not absent.
  it('a Tier 3 browser candidate carries `phonetic: false`', async () => {
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qj9z', title: 'Today', href: '/sounds/brand/b006qj9z' },
    ])

    const result = await mergedAudioSearch(mockPage, 'today')

    expect(byId(result.candidates, 'b006qj9z').phonetic).toBe(false)
  })
})

// ── Group 4 (resolution-verdict-and-confirm, task 4.6b) — the phonetic score cap ─
//
// The hazard this closes is a CONFIGURATION one, not a scoring one. The
// orchestrator's `DeterministicClear` arm deliberately never evaluates a confirm
// trigger, and the reason that is safe is "a phonetic-only match is kept below
// HIGH_CONFIDENCE". But there are two independently configured HIGH_CONFIDENCE
// values on two different hosts (`RADIOBOX_RESOLVER_HIGH_CONFIDENCE` and
// `RADIOBOX_RANK_HIGH_CONFIDENCE`) with no cross-check, so "below HIGH_CONFIDENCE"
// was a promise held by deploy discipline.
//
// Structural half of the remedy: a phonetic candidate's EMITTED score is capped at
// `PHONETIC_SCORE_CAP`, stated once, rather than being whatever the token scorer
// happens to produce for a title the query never actually matched. The cap is
// deliberately above the orchestrator's `MIN_PLAUSIBLE` default (0.4) — a
// sound-alike must stay rankable, offerable and playable-on-confirmation; it must
// only stop being auto-playable.

describe('mergedAudioSearch — a phonetic candidate\'s emitted score is capped', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(searchCandidates).mockResolvedValue([])
    setCatalogCache(new Map())
    setProgrammesIndex(new Map())
  })

  const byId = (cands: readonly { programme_id: string }[], pid: string) =>
    cands.find(c => c.programme_id === pid)!

  // The cap must sit strictly between the orchestrator's MIN_PLAUSIBLE default
  // (0.4 — below it a candidate is trimmed out of the ranker prompt entirely and
  // can never be offered) and its HIGH_CONFIDENCE default (0.9). Pinned as a
  // value, because both neighbours live in another service and another language.
  it('the cap sits above MIN_PLAUSIBLE and below HIGH_CONFIDENCE', () => {
    expect(PHONETIC_SCORE_CAP).toBeGreaterThan(0.4)
    expect(PHONETIC_SCORE_CAP).toBeLessThan(0.9)
    expect(PHONETIC_SCORE_CAP).toBe(SINGLE_TOKEN_CAP)
  })

  it('directory leg: a phonetic hit that would score above the cap is capped', async () => {
    setCatalogCache(new Map([
      // Token-best (0.667) and fresher, so it wins `bestTokenMatch` and the
      // phonetic pass looks elsewhere.
      ['b000aaaa', makeEntry('b000aaaa', 'Sunday Worship Extra', '2026-07-02T09:00:00+0100')],
      // Double Metaphone distance 0 from the query, and its RAW token score is
      // also 0.667 — comfortably above the cap, so the cap is observable.
      ['b000bbbb', makeEntry('b000bbbb', 'Sunday Worship Servis', '2026-07-01T09:00:00+0100')],
    ]))

    const result = await mergedAudioSearch(mockPage, 'sunday worship service')

    const phon = byId(result.candidates, 'b000bbbb')
    expect(phon.phonetic).toBe(true)
    // Raw token score, for contrast: the cap is doing real work here.
    expect(scoreTitle('sunday worship service', 'Sunday Worship Servis')).toBeCloseTo(2 / 3, 5)
    expect(phon.score).toBe(PHONETIC_SCORE_CAP)
    // …and the token match beside it is untouched.
    expect(byId(result.candidates, 'b000aaaa').score).toBeCloseTo(2 / 3, 5)
    expect(byId(result.candidates, 'b000aaaa').phonetic).toBe(false)
  })

  it('index leg: a phonetic hit that would score above the cap is capped', async () => {
    setProgrammesIndex(indexMap(
      makeIndexEntry('b000aaaa', 'Sunday Worship Extra'),
      makeIndexEntry('b000bbbb', 'Sunday Worship Servis'),
    ))

    const result = await mergedAudioSearch(mockPage, 'sunday worship service')

    const phon = byId(result.candidates, 'b000bbbb')
    expect(phon.phonetic).toBe(true)
    expect(phon.score).toBe(PHONETIC_SCORE_CAP)
    expect(byId(result.candidates, 'b000aaaa').score).toBeCloseTo(2 / 3, 5)
  })

  // The cap must not silently refuse a sound-alike: below the orchestrator's
  // MIN_PLAUSIBLE a candidate is trimmed out of the ranker prompt whenever a
  // plausible sibling exists, so it could never be OFFERED for confirmation —
  // which would turn "ask before playing" into "never play at all".
  it('a capped phonetic candidate stays above the orchestrator\'s MIN_PLAUSIBLE floor', async () => {
    setCatalogCache(new Map([
      ['b000aaaa', makeEntry('b000aaaa', 'Sunday Worship Extra', '2026-07-02T09:00:00+0100')],
      ['b000bbbb', makeEntry('b000bbbb', 'Sunday Worship Servis', '2026-07-01T09:00:00+0100')],
    ]))

    const result = await mergedAudioSearch(mockPage, 'sunday worship service')

    expect(byId(result.candidates, 'b000bbbb').score).toBeGreaterThanOrEqual(0.4)
  })

  // A cap that only lowers is not the same as a cap that rewrites: a phonetic hit
  // whose token score is already weak keeps that weaker score, so ordering below
  // the cap is unchanged.
  // spec: podcasts/phonetic-near-miss-surfaces-a-candidate-without-short-circuiting
  it('a phonetic hit already below the cap keeps its own (lower) score', async () => {
    setCatalogCache(new Map([
      ['p02nrss1', makeEntry('p02nrss1', 'More or Less')],
      ['b006qk11', makeEntry('b006qk11', 'Less Ordinary')],
    ]))

    const result = await mergedAudioSearch(mockPage, 'moral less')

    const phon = byId(result.candidates, 'p02nrss1')
    expect(phon.phonetic).toBe(true)
    expect(phon.score).toBeCloseTo(1 / 3, 5)
    expect(phon.score).toBeLessThan(PHONETIC_SCORE_CAP)
  })

  // The cap is applied where the emitted score is COMPUTED (the merge), so it also
  // governs the merged ordering: a capped sound-alike cannot outrank a genuine
  // token match that scores between the cap and the sound-alike's raw score.
  it('the cap governs merge order, not just the emitted number', async () => {
    setCatalogCache(new Map([
      // Token-best, so the phonetic pass looks past it to b000bbbb.
      ['b000aaaa', makeEntry('b000aaaa', 'Sunday Worship Extra', '2026-07-02T09:00:00+0100')],
      ['b000bbbb', makeEntry('b000bbbb', 'Sunday Worship Servis', '2026-07-01T09:00:00+0100')],
    ]))
    vi.mocked(searchCandidates).mockResolvedValue([
      // Raw 0.6 — below the sound-alike's raw 0.667, above the 0.5 cap.
      { programme_id: 'b000cccc', title: 'Sunday Worship Service Live Home', href: '/sounds/brand/b000cccc' },
    ])

    const result = await mergedAudioSearch(mockPage, 'sunday worship service')

    const ids = result.candidates.map(c => c.programme_id)
    expect(ids.indexOf('b000cccc')).toBeLessThan(ids.indexOf('b000bbbb'))
  })
})

// ── Group 5 (resolution-verdict-and-confirm, task 5.2) — the re-entry re-search ─
//
// When the user answers a `PickFrom`, the orchestrator's `RunAnswer` re-enters the
// BBC skill with the chosen candidate's LABEL as the utterance, so the resolver is
// asked again — this time for the candidate's EXACT catalogue title.
//
// Group 4's report claimed that second search comes back `phonetic: false`, and
// that claim is load-bearing rather than cosmetic. `ranking.rs`'s `select` refuses
// to deterministic-clear a `phonetic: true` candidate (task 4.6), and
// `skills::bbc::may_open_window` refuses to open a SECOND window on a turn that
// arrived through one. So if the re-search still read `phonetic: true`, confirming
// a sound-alike would route to `Ambiguous` on a `is_follow_up` turn and REFUSE —
// the user would say "yes, that one" and be told the box could not find it.
//
// It holds, and these pin why: the phonetic pass is gated behind a token miss on
// BOTH legs, and an exact title is a token hit at 1.0. `tier1Search` returns at
// `best.score >= HIGH_CONFIDENCE` before the phonetic loop; `programmesIndexSearch`
// early-outs at the same gate. There is no route by which the re-search re-marks
// the candidate.
describe('mergedAudioSearch — an answered candidate re-searched by its exact title', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(searchCandidates).mockResolvedValue([])
    setCatalogCache(new Map())
    setProgrammesIndex(new Map())
  })

  const byId = (cands: readonly { programme_id: string }[], pid: string) =>
    cands.find(c => c.programme_id === pid)!

  it('directory leg: the sound-alike that was offered comes back as a token match', async () => {
    setCatalogCache(new Map([
      ['p02nrss1', makeEntry('p02nrss1', 'More or Less')],
      ['b006qk11', makeEntry('b006qk11', 'Less Ordinary')],
    ]))

    // Turn 1 — the mishearing that opens the window. p02nrss1 is offered BECAUSE
    // it was matched by sound.
    const asked = await mergedAudioSearch(mockPage, 'moral less')
    expect(byId(asked.candidates, 'p02nrss1').phonetic).toBe(true)

    // Turn 2 — the answer. `RunAnswer` re-enters with the LABEL, so the query is
    // the candidate's own title.
    const answered = await mergedAudioSearch(mockPage, 'More or Less')

    expect(answered.candidates).toHaveLength(1)
    expect(answered.candidates[0].programme_id).toBe('p02nrss1')
    expect(answered.candidates[0].phonetic).toBe(false)
    // Above HIGH_CONFIDENCE and uncapped — so the orchestrator can deterministic-
    // clear it and play without asking a second time.
    expect(answered.candidates[0].score).toBe(1)
    expect(answered.rankPathPre).toBe('catalog_short_circuit')
  })

  it('index leg: same, on the route that does NOT short-circuit', async () => {
    // The programmes index never joins `tier1[]`, so an answered index title takes
    // the merged path rather than the catalog short-circuit — a genuinely
    // different route out of `mergedAudioSearch`, and the one `tasks.md` 4.4 leans
    // on when it says "an answered programmes-index title never short-circuits".
    setProgrammesIndex(indexMap(
      makeIndexEntry('p02nrss1', 'More or Less'),
      makeIndexEntry('b006qk11', 'Less Ordinary'),
    ))

    const asked = await mergedAudioSearch(mockPage, 'moral less')
    expect(byId(asked.candidates, 'p02nrss1').phonetic).toBe(true)

    const answered = await mergedAudioSearch(mockPage, 'More or Less')

    const chosen = byId(answered.candidates, 'p02nrss1')
    expect(chosen.phonetic).toBe(false)
    expect(chosen.score).toBe(1)
    expect(answered.rankPathPre).toBe('merged')
  })
})
