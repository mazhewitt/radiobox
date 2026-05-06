/**
 * Unit tests for the merged Tier 1 + Tier 3 candidate path.
 * Tasks 9.1–9.4.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { Page } from 'playwright'

// ── Mocks ──────────────────────────────────────────────────────────────────────

vi.mock('../../src/catalog.js', () => ({
  resolvePodcastId: vi.fn(() => null),
  getBrandLabel: vi.fn(() => null),
  resolveStationId: vi.fn(() => null),
}))

vi.mock('../../src/resolver.js', () => ({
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

import { mergedAudioSearch } from '../../src/mergedSearch.js'
import { searchCandidates } from '../../src/resolver.js'
import { resolvePodcastId, getBrandLabel } from '../../src/catalog.js'
import { scoreTitle } from '../../src/resolveRoute.js'

// Dummy page — Tier 1 search doesn't use the Page at all.
const mockPage = {} as Page

// ── Tests ──────────────────────────────────────────────────────────────────────

describe('mergedAudioSearch', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    // Default: Tier 3 returns nothing
    vi.mocked(searchCandidates).mockResolvedValue([])
  })

  // 9.1 ─── Short-circuit: Tier 1 returns single high-confidence candidate
  it('9.1 short-circuits on a single high-confidence Tier 1 hit', async () => {
    vi.mocked(resolvePodcastId).mockReturnValue('b006qykl')
    vi.mocked(getBrandLabel).mockReturnValue('In Our Time')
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

  // 9.2 ─── Dedup: Tier 1 and Tier 3 overlap on same PID → Tier 1 wins
  it('9.2 deduplicates overlapping PIDs, Tier 1 candidate wins', async () => {
    vi.mocked(resolvePodcastId).mockReturnValue('b006qj9z')
    vi.mocked(getBrandLabel).mockReturnValue('Today')
    vi.mocked(scoreTitle).mockReturnValue(0.33) // below HIGH_CONFIDENCE → merge path

    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b006qj9z', title: 'Today - BBC Radio 4', href: '/sounds/play/b006qj9z' },
      { programme_id: 'b000extra', title: 'Today in Parliament', href: '/sounds/play/b000extra' },
    ])

    const result = await mergedAudioSearch(mockPage, 'today')

    expect(result.rankPathPre).toBe('merged')

    // b006qj9z should appear exactly once and carry the Tier 1 source annotation
    const todayCands = result.candidates.filter(c => c.programme_id === 'b006qj9z')
    expect(todayCands).toHaveLength(1)
    expect(todayCands[0].source).toBe('tier1')

    // The Tier 3-only candidate should be present with tier3 annotation
    const parliamentCands = result.candidates.filter(c => c.programme_id === 'b000extra')
    expect(parliamentCands).toHaveLength(1)
    expect(parliamentCands[0].source).toBe('tier3')

    expect(result.shortCircuitedTier3).toBe(false)
    expect(result.tier1Count).toBe(1)
    expect(result.tier3Count).toBe(2)
    expect(result.candidates).toHaveLength(2) // 1 merged (tier1 wins), 1 tier3-only
  })

  // 9.3 ─── Non-catalog brand: Tier 1 empty, Tier 3 returns results — NOT a 404
  it('9.3 returns Tier 3 candidates for non-catalog brand without erroring', async () => {
    vi.mocked(resolvePodcastId).mockReturnValue(null) // not in catalog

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
})
