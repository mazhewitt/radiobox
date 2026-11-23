/**
 * content-resolution: an index match is a Tier 3 candidate, not a Tier 1 one.
 *
 * End to end through the real merged search and the real cascade: a heard
 * query that matches only the supplementary programmes index (not the podcast
 * directory) must come out as a tier3 `/sounds/brand/<pid>` candidate, stay
 * out of `tier1_count` and the short-circuit, and play via brand→episode
 * resolution then Tier 2 MediaSelector, never via RSS.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

import { runWithTurnId } from '../../src/span.js'
import { phoneticEncode } from '../../src/catalog/directory.js'
import type { ProgrammesIndexEntry } from '../../src/catalog/programmesIndex.js'

vi.mock('../../src/tiers/tier1Rss.js', () => ({
  resolvePodcast: vi.fn(),
}))

vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({
  resolveLiveRadio: vi.fn(),
  resolveOnDemand: vi.fn(),
}))

vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(async () => []),
  resolveOnDemand: vi.fn(),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

vi.mock('../../src/resolver/brandEpisode.js', () => ({
  resolveBrandEpisodeVpid: vi.fn(),
}))

import { setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { resolveOnDemand as tier2OnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveOnDemand as browserOnDemand } from '../../src/resolver/vpidExtraction.js'
import { resolveBrandEpisodeVpid } from '../../src/resolver/brandEpisode.js'
import { createResolver } from '../../src/resolver/index.js'

const INDEX_PID = 'b006qptc'

function indexEntry(pid: string, title: string): ProgrammesIndexEntry {
  return {
    programme_id: pid,
    title,
    kind: 'brand',
    network_id: 'radio4',
    first_broadcast_date: '',
    title_phonetic: phoneticEncode(title),
  }
}

let fetchStub: ReturnType<typeof vi.spyOn>

beforeEach(() => {
  vi.clearAllMocks()
  // Any RSS probe or feed fetch would be a Tier 1 attempt: answer 404 and record it.
  fetchStub = vi.spyOn(global, 'fetch').mockResolvedValue(new Response('', { status: 404 }))
  setCatalogCache(new Map())
  setProgrammesIndex(new Map([[INDEX_PID, indexEntry(INDEX_PID, 'The World at One')]]))
})

afterEach(() => {
  fetchStub.mockRestore()
  setProgrammesIndex(new Map())
})

function buildResolver() {
  const logged: Record<string, unknown>[] = []
  const log = {
    info: vi.fn((obj: Record<string, unknown>) => { logged.push(obj) }),
    warn: vi.fn(),
    error: vi.fn(),
  }
  const deps = {
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' })),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'uk_ok' }) as any),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    log,
  }
  return { resolver: createResolver(deps as any), logged, log }
}

function inTurn<T>(log: unknown, fn: () => Promise<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    runWithTurnId('test-turn', 'self', log as any, () => { fn().then(resolve, reject) })
  })
}

describe('content-resolution: an index match is a Tier 3 candidate, not a Tier 1 one', () => {
  // spec: content-resolution/an-index-match-is-a-tier-3-candidate-not-a-tier-1-one
  it('index-only match is a tier3 brand candidate, outside tier1_count and the short-circuit, played via brand JSON then Tier 2, never RSS', async () => {
    vi.mocked(resolveBrandEpisodeVpid).mockResolvedValue({ vpid: 'p0vpid01', title: 'The World at One', episodePid: 'm0episode1' } as any)
    vi.mocked(tier2OnDemand).mockResolvedValue({
      tier: 'tier2',
      title: 'The World at One',
      stream_url: 'https://example.invalid/wato.m3u8',
      programme_id: null,
      vpid: 'p0vpid01',
      expires_at: null,
    } as any)

    // THEN: the emitted candidate (via the candidate-list search) carries tier3 + brand href.
    const search = buildResolver()
    const merged = await inTurn(search.log, () => search.resolver.searchAudio('the world at one'))
    expect(merged.candidates).toHaveLength(1)
    expect(merged.candidates[0]).toMatchObject({
      programme_id: INDEX_PID,
      source: 'tier3',
      href: `/sounds/brand/${INDEX_PID}`,
    })
    // AND: excluded from tier1_count and from the deterministic-clear short-circuit.
    expect(merged.tier1Count).toBe(0)
    expect(merged.programmesIndexCount).toBe(1)
    expect(merged.shortCircuitedTier3).toBe(false)
    expect(merged.rankPathPre).toBe('merged')
    const searchLine = search.logged.find(l => l.query === 'the world at one' && 'tier1_count' in l)!
    expect(searchLine.tier1_count).toBe(0)
    expect(searchLine.short_circuited_tier3).toBe(false)

    // AND: it plays via brand→episode resolution then Tier 2, never via RSS.
    vi.mocked(resolveBrandEpisodeVpid).mockClear()
    fetchStub.mockClear()
    const play = buildResolver()
    const resolved = await inTurn(play.log, () =>
      play.resolver.resolveContent({ kind: 'audio_search', name: 'the world at one' } as any))

    expect(resolved.tier).toBe('tier2')
    expect(resolved.stream_url).toBe('https://example.invalid/wato.m3u8')
    expect(resolved.programme_id).toBe(INDEX_PID)
    expect(resolveBrandEpisodeVpid).toHaveBeenCalledWith(INDEX_PID)
    expect(tier2OnDemand).toHaveBeenCalledWith('p0vpid01', 'The World at One')
    expect(vi.mocked(resolveBrandEpisodeVpid).mock.invocationCallOrder[0])
      .toBeLessThan(vi.mocked(tier2OnDemand).mock.invocationCallOrder[0])
    expect(resolvePodcast).not.toHaveBeenCalled()
    expect(browserOnDemand).not.toHaveBeenCalled()
    expect(fetchStub).not.toHaveBeenCalled()
  })
})
