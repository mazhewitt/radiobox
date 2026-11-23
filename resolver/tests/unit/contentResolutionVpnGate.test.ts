/**
 * content-resolution: the Tier 2 VPN gate driven by the REAL geo-IP probe
 * (`getVpnReadiness` in src/vpn.ts, BBC userinfo over `fetch`), not a stubbed
 * readiness value. Only `fetch` and the tier work units are doubles.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

import { ResolverError } from '../../src/types.js'
import type { Candidate } from '../../src/resolver/vpidExtraction.js'

vi.mock('../../src/tiers/tier1Rss.js', () => ({ resolvePodcast: vi.fn() }))
vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({ resolveLiveRadio: vi.fn(), resolveOnDemand: vi.fn() }))
vi.mock('../../src/resolver/vpidExtraction.js', () => ({ resolveOnDemand: vi.fn() }))
vi.mock('../../src/mergedSearch.js', () => ({ mergedAudioSearch: vi.fn() }))
vi.mock('../../src/resolver/brandEpisode.js', () => ({ resolveBrandEpisodeVpid: vi.fn() }))

import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { resolveOnDemand as t2OnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveOnDemand as vpidExtract } from '../../src/resolver/vpidExtraction.js'
import { resolveBrandEpisodeVpid } from '../../src/resolver/brandEpisode.js'
import { createResolver } from '../../src/resolver/index.js'
import { clearVpnCache, getVpnReadiness } from '../../src/vpn.js'

type Probe = 'gb' | 'timeout' | 'error'

function abortError() {
  const e = new Error('aborted')
  e.name = 'AbortError'
  return e
}

/** Stub the userinfo probe; returns the fetch mock so the call can be inspected. */
function stubProbe(probe: Probe) {
  const fetchMock = vi.fn(async (_url: unknown) => {
    if (probe === 'timeout') throw abortError()
    if (probe === 'error') throw new Error('ECONNREFUSED')
    return { ok: true, json: async () => ({ 'X-Country': 'gb', 'X-Ip_is_uk_combined': 'yes' }) }
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

function resolverWithRealProbe() {
  return createResolver({
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: () => getVpnReadiness(),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }) as any),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
  } as any)
}

const onDemandBrand: Candidate = { programme_id: 'b006qykl', title: 'In Our Time', href: '/sounds/brand/b006qykl', source: 'tier3' }
const onDemandPlay: Candidate = { programme_id: 'p0abc123', title: 'In Our Time', href: '/sounds/play/p0abc123', source: 'tier3' }
const podcast: Candidate = { programme_id: 'b006qykl', title: 'Desert Island Discs', href: '/sounds/brand/b006qykl', source: 'tier1' }
const rssOk = { tier: 'tier1', title: 'Ep', stream_url: 'https://rss/ep.mp3', programme_id: 'b006qykl', vpid: null, expires_at: null }
const t2Ok = { tier: 'tier2', title: 'In Our Time', stream_url: 'https://ms/uk.mpd', vpid: 'p0vpid', expires_at: null }

beforeEach(() => {
  vi.resetAllMocks()
  clearVpnCache()
})
afterEach(() => {
  vi.unstubAllGlobals()
  clearVpnCache()
})

describe('content-resolution: VPN available, Tier 2 API request proceeds', () => {
  // spec: content-resolution/vpn-is-available-tier-2-api-request-proceeds
  it('a GB geo-IP probe lets an on-demand request reach MediaSelector and returns its UK result', async () => {
    const fetchMock = stubProbe('gb')
    vi.mocked(resolveBrandEpisodeVpid).mockResolvedValue({ vpid: 'p0vpid', title: 'In Our Time', episodePid: 'm0001' } as any)
    vi.mocked(t2OnDemand).mockResolvedValue(t2Ok as any)

    const result = await resolverWithRealProbe().resolveContent({ kind: 'audio_candidate', candidate: onDemandBrand })

    // The probe ran and asked BBC userinfo for the geo answer.
    expect(fetchMock).toHaveBeenCalledTimes(1)
    expect(String(fetchMock.mock.calls[0][0])).toBe('https://www.bbc.co.uk/userinfo')
    // MediaSelector was called with the acquired vpid, and its UK manifest is the answer.
    expect(t2OnDemand).toHaveBeenCalledWith('p0vpid', 'In Our Time')
    expect(result).toMatchObject({ tier: 'tier2', stream_url: 'https://ms/uk.mpd', programme_id: 'b006qykl', episode_pid: 'm0001' })
  })
})

describe('content-resolution: health check cannot be determined, Tier 2 API request is deferred', () => {
  for (const probe of ['timeout', 'error'] as const) {
    // spec: content-resolution/health-check-cannot-be-determined-tier-2-api-request-is-deferred
    it(`a probe ${probe} refuses an on-demand request with 503 vpn_unavailable and attempts no Tier 2 / Tier 3 work`, async () => {
      stubProbe(probe)
      // The raw readiness reports the VPN as unavailable.
      expect(await getVpnReadiness()).toMatchObject({
        connected: false,
        reason: probe === 'timeout' ? 'check_timeout' : 'check_failed',
      })

      for (const candidate of [onDemandBrand, onDemandPlay]) {
        const error = await resolverWithRealProbe()
          .resolveContent({ kind: 'audio_candidate', candidate })
          .then(() => null, e => e)
        expect(error).toBeInstanceOf(ResolverError)
        expect((error as ResolverError).kind).toBe('vpn_unavailable')
        expect((error as ResolverError).status).toBe(503)
      }
      expect(resolveBrandEpisodeVpid).not.toHaveBeenCalled()
      expect(vpidExtract).not.toHaveBeenCalled()
      expect(t2OnDemand).not.toHaveBeenCalled()
    })

    // spec: content-resolution/health-check-cannot-be-determined-tier-2-api-request-is-deferred
    it(`a probe ${probe} still resolves a Tier 1 podcast candidate via RSS`, async () => {
      stubProbe(probe)
      vi.mocked(resolvePodcast).mockResolvedValue(rssOk as any)

      const result = await resolverWithRealProbe().resolveContent({ kind: 'audio_candidate', candidate: podcast })

      expect(result).toMatchObject({ tier: 'tier1', stream_url: 'https://rss/ep.mp3' })
      expect(t2OnDemand).not.toHaveBeenCalled()
    })
  }
})
