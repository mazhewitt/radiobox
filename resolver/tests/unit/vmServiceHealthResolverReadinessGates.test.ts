/**
 * vm-service-health: with a UK-eligible exit and a ready browser, the
 * resolver passes its own readiness checks and performs a browser-driven
 * on-demand resolution. Readiness is injected through the resolver's deps;
 * the tier work units are doubles so every attempt is visible.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

import type { Candidate } from '../../src/resolver/vpidExtraction.js'
import type { VpnReadiness } from '../../src/vpn.js'

vi.mock('../../src/tiers/tier1Rss.js', () => ({ resolvePodcast: vi.fn() }))
vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({ resolveLiveRadio: vi.fn(), resolveOnDemand: vi.fn() }))
vi.mock('../../src/resolver/vpidExtraction.js', () => ({ resolveOnDemand: vi.fn() }))
vi.mock('../../src/resolver/searchAudio.js', () => ({ searchAudio: vi.fn(), passesRelevanceFloor: vi.fn(() => true) }))
vi.mock('../../src/mergedSearch.js', () => ({ mergedAudioSearch: vi.fn() }))
vi.mock('../../src/resolver/brandEpisode.js', () => ({ resolveBrandEpisodeVpid: vi.fn() }))

import { resolveOnDemand as t2OnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveOnDemand as vpidExtract } from '../../src/resolver/vpidExtraction.js'
import { createResolver } from '../../src/resolver/index.js'

const UK: VpnReadiness = { connected: true, detected_country: 'GB', last_check: '2026-11-24T00:00:00Z' }

function readyResolver() {
  const getPage = vi.fn(async () => ({}) as any)
  const getBrowserStatus = vi.fn(() => ({ state: 'ready' }))
  const getVpnReadiness = vi.fn(async () => UK)
  const resolver = createResolver({
    getPage,
    getBrowserStatus,
    resolveStationId: vi.fn(() => 'bbc_radio_fourfm'),
    getVpnReadiness,
    getCookieHeader: vi.fn(async () => 'session=stub'),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }) as any),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
  } as any)
  return { resolver, getPage, getBrowserStatus, getVpnReadiness }
}

const onDemandPlay: Candidate = { programme_id: 'p0abc123', title: 'In Our Time', href: '/sounds/play/p0abc123', source: 'tier3' }
const t2Ok = { tier: 'tier2', title: 'In Our Time', stream_url: 'https://ms/uk.mpd', vpid: 'p0vpid', expires_at: null }

beforeEach(() => {
  vi.resetAllMocks()
})

describe('vm-service-health: resolver gates on its own readiness', () => {
  // spec: vm-service-health/orchestrator-proceeds-when-vpn-and-browser-are-both-ready
  it('performs a browser-driven on-demand resolution when the exit is UK and the browser is ready', async () => {
    const { resolver, getPage, getBrowserStatus, getVpnReadiness } = readyResolver()
    vi.mocked(vpidExtract).mockResolvedValue({ vpid: 'p0vpid', title: 'In Our Time', id: 'p0abc123' } as any)
    vi.mocked(t2OnDemand).mockResolvedValue(t2Ok as any)

    const result = await resolver.resolveContent({ kind: 'audio_candidate', candidate: onDemandPlay })

    expect(getVpnReadiness).toHaveBeenCalled()
    expect(getBrowserStatus).toHaveBeenCalled()
    expect(getPage).toHaveBeenCalledTimes(1)
    expect(vpidExtract).toHaveBeenCalledTimes(1)
    expect(t2OnDemand).toHaveBeenCalledWith('p0vpid', 'In Our Time')
    expect(result).toMatchObject({ tier: 'tier2', stream_url: 'https://ms/uk.mpd' })
  })
})
