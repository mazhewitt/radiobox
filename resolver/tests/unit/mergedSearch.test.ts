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

// scoreTitle is a pure function exported from resolveRoute.
// Mock the module so mergedSearch can import it without pulling in Fastify/browser stacks.
vi.mock('../../src/resolveRoute.js', () => ({
  scoreTitle: vi.fn(() => 0),
  ensureVpnReady: vi.fn(async () => {}),
  registerResolveRoute: vi.fn(),
}))

// ── Imports after mocks ────────────────────────────────────────────────────────

import { mergedAudioSearch, setCatalogCache } from '../../src/mergedSearch.js'
import { searchCandidates } from '../../src/resolver/vpidExtraction.js'
import { scoreTitle } from '../../src/resolveRoute.js'
import type { CatalogEntry } from '../../src/catalog/refresher.js'

// Dummy page — Tier 1 search doesn't use the Page at all.
const mockPage = {} as Page

function makeEntry(pid: string, title: string): CatalogEntry {
  return { programme_id: pid, brand_title: title, latest_episode_vpid: null, latest_episode_title: null, fetched_at: '' }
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
    vi.mocked(scoreTitle).mockReturnValue(1.0) // above HIGH_CONFIDENCE (0.9)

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
    vi.mocked(scoreTitle).mockReturnValue(1.0) // above HIGH_CONFIDENCE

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

  // 4.3 ─── Cache-based Tier 1 returns correct entry for high-scoring brand
  it('4.3 tier1 leg returns the cached entry when brand title scores above HIGH_CONFIDENCE', async () => {
    setCatalogCache(new Map([
      ['b006qykl', makeEntry('b006qykl', 'In Our Time')],
      ['b006qnmr', makeEntry('b006qnmr', 'Desert Island Discs')],
    ]))
    // Only "In Our Time" should score high
    vi.mocked(scoreTitle).mockImplementation((_query, title) =>
      title === 'In Our Time' ? 1.0 : 0.1,
    )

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
    setCatalogCache(new Map())
    vi.mocked(searchCandidates).mockResolvedValue([])
    vi.mocked(scoreTitle).mockReturnValue(0) // always below threshold → merge path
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
    vi.mocked(scoreTitle).mockReturnValue(1.0) // above HIGH_CONFIDENCE → short-circuit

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
