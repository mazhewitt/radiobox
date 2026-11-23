/**
 * A PID with no directory catalog entry (the BBC News brand, p002vsmz, which
 * has no podcast feed) must come out of the merged search as a tier3
 * /sounds/brand/<pid> candidate, and the cascade must then resolve it via the
 * brand path without ever entering the Tier 1 RSS resolver.
 *
 * Real mergedSearch + real cascade; only the network-facing tier modules are
 * stubbed.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

vi.mock('../../src/tiers/tier1Rss.js', () => ({ resolvePodcast: vi.fn() }))
vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({ resolveLiveRadio: vi.fn(), resolveOnDemand: vi.fn() }))
vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  resolveOnDemand: vi.fn(),
  searchCandidates: vi.fn(async () => []),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))
vi.mock('../../src/resolver/brandEpisode.js', () => ({ resolveBrandEpisodeVpid: vi.fn() }))

import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { resolveOnDemand as t2OnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveBrandEpisodeVpid } from '../../src/resolver/brandEpisode.js'
import { setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { createResolver } from '../../src/resolver/index.js'

function deps() {
  return {
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' })),
    getCookieHeader: vi.fn(async () => undefined),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }) as any),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
  }
}

describe('podcasts: a PID absent from the catalog', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    setCatalogCache(new Map())
    setProgrammesIndex(new Map())
    vi.mocked(resolveBrandEpisodeVpid).mockResolvedValue({ vpid: 'p0vpid01', title: 'BBC News', episodePid: 'p0ep0001' } as any)
    vi.mocked(t2OnDemand).mockResolvedValue({ url: 'https://example.invalid/stream.m3u8', title: 'BBC News' } as any)
    vi.mocked(resolvePodcast).mockRejectedValue(new Error('tier1 RSS must not be entered'))
  })

  // spec: podcasts/a-pid-absent-from-the-catalog-resolves-via-the-brand-path-not-rss
  it('resolves via the tier3 brand path and never enters Tier 1 RSS', async () => {
    const resolver = createResolver(deps() as any)

    const search = await resolver.searchAudio('p002vsmz')
    expect(search.candidates).toHaveLength(1)
    expect(search.candidates[0].source).toBe('tier3')
    expect(search.candidates[0].href).toBe('/sounds/brand/p002vsmz')

    const resolved = await resolver.resolveContent({ kind: 'audio_search', name: 'p002vsmz' } as any)
    expect(resolvePodcast).not.toHaveBeenCalled()
    expect(resolveBrandEpisodeVpid).toHaveBeenCalledWith('p002vsmz')
    expect(resolved).toMatchObject({ programme_id: 'p002vsmz', url: 'https://example.invalid/stream.m3u8' })
  })
})
