/**
 * content-resolution: a live-radio resolve goes to Tier 2 first, which produces
 * a BBC live HLS manifest URL (MediaSelector, HLS preferred over DASH, or the
 * deterministic manifest on `selectionunavailable` / skip), and there is no
 * Tier 3 browser fallback — a Tier 2 failure is `tier_exhausted` (422).
 *
 * Drives the real cascade AND the real Tier 2 module; only `fetch` (the
 * MediaSelector call) and the other tiers' modules are stubbed.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

import { runWithTurnId } from '../../src/span.js'
import { ResolverError } from '../../src/types.js'

vi.mock('../../src/tiers/tier1Rss.js', () => ({ resolvePodcast: vi.fn() }))
vi.mock('../../src/resolver/vpidExtraction.js', () => ({ resolveOnDemand: vi.fn() }))
vi.mock('../../src/mergedSearch.js', () => ({ mergedAudioSearch: vi.fn() }))
vi.mock('../../src/resolver/brandEpisode.js', () => ({ resolveBrandEpisodeVpid: vi.fn() }))

import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { resolveOnDemand as vpidExtract } from '../../src/resolver/vpidExtraction.js'
import { mergedAudioSearch } from '../../src/mergedSearch.js'
import { createResolver } from '../../src/resolver/index.js'

const UK_DETERMINISTIC =
  'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.m3u8'
const WW_DETERMINISTIC =
  'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/cfs/bbc_radio_fourfm.m3u8'

// DASH listed FIRST so that picking HLS is a preference, not list order.
const MEDIA_SELECTOR_HLS_AND_DASH = {
  media: [{
    connection: [
      { dpw: 50, protocol: 'https', supplier: 'akamai_audio_live_uk', href: 'https://files.bbci.test/aks/bbc_radio_fourfm.mpd', transferFormat: 'dash' },
      { dpw: 50, protocol: 'https', supplier: 'cloudfront_audio_live_uk', href: 'https://files.bbci.test/cfs/bbc_radio_fourfm.mpd', transferFormat: 'dash' },
      { dpw: 50, protocol: 'https', supplier: 'akamai_audio_live_uk', href: 'https://files.bbci.test/aks/bbc_radio_fourfm.m3u8', transferFormat: 'hls' },
    ],
  }],
}

type Span = [string, Record<string, unknown>]
let spans: Span[] = []

function deps(feed: { feed: 'uk' | 'ww'; degraded: boolean; basis: string }) {
  return {
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn((n: string) => (n === 'Radio 4' ? 'bbc_radio_fourfm' : null)),
    getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' })),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    getLiveFeedDecision: vi.fn(async () => feed as any),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
  }
}

async function resolveLive(feed = { feed: 'uk' as 'uk' | 'ww', degraded: false, basis: 'probe_gb' }) {
  const resolver = createResolver(deps(feed))
  const log = {
    info: (obj: Record<string, unknown>) => {
      if (obj.schema !== 'radiobox.span/v1') return
      const { stage, attrs } = JSON.parse(JSON.stringify(obj))
      spans.push([stage, attrs])
    },
  }
  return await new Promise<{ result?: any; error?: any }>((resolve) => {
    runWithTurnId('t', 'inherited', log, () => {
      resolver.resolveContent({ kind: 'live_radio', name: 'Radio 4' })
        .then(result => resolve({ result }), error => resolve({ error }))
    })
  })
}

function expectNoBrowserOrRssWork() {
  expect(vi.mocked(mergedAudioSearch)).not.toHaveBeenCalled()
  expect(vi.mocked(vpidExtract)).not.toHaveBeenCalled()
  expect(vi.mocked(resolvePodcast)).not.toHaveBeenCalled()
}

function expectTierOrder(tier2Outcome: string) {
  expect(spans.map(([stage]) => stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
  expect(spans[0][1]).toMatchObject({ outcome: 'skip', skip_reason: 'live_radio' })
  expect(spans[1][1]).toMatchObject({ outcome: tier2Outcome })
  expect(spans[2][1]).toEqual({ outcome: 'skip', skip_reason: 'live_radio_no_tier3' })
}

beforeEach(() => {
  vi.resetAllMocks()
  spans = []
})

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('content-resolution — live radio uses URL-producing Tier 2 first', () => {
  // spec: content-resolution/live-radio-tier-order-uses-url-producing-tier-2-first
  it('live radio resolves through Tier 2 MediaSelector to an HLS manifest URL, preferring HLS over DASH, with Tier 3 skipped', async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify(MEDIA_SELECTOR_HLS_AND_DASH), { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    const { result, error } = await resolveLive()

    expect(error).toBeUndefined()
    expect(result.tier).toBe('tier2')
    expect(result.stream_url).toBe('https://files.bbci.test/aks/bbc_radio_fourfm.m3u8')
    expect(fetchMock).toHaveBeenCalledOnce()
    expect(String((fetchMock.mock.calls[0] as unknown[])[0])).toContain('urn:bbc:pips:pid:bbc_radio_fourfm')
    expectTierOrder('win')
    expectNoBrowserOrRssWork()
  })

  // spec: content-resolution/live-radio-tier-order-uses-url-producing-tier-2-first
  it('live radio falls back to the deterministic UK HLS manifest when MediaSelector answers selectionunavailable', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response(
      JSON.stringify({ result: 'selectionunavailable', errors: [{ id: 'selectionunavailable' }] }), { status: 200 })))

    const { result, error } = await resolveLive()

    expect(error).toBeUndefined()
    expect(result.tier).toBe('tier2')
    expect(result.stream_url).toBe(UK_DETERMINISTIC)
    expectTierOrder('win')
    expectNoBrowserOrRssWork()
  })

  // spec: content-resolution/live-radio-tier-order-uses-url-producing-tier-2-first
  it('live radio on a non-UK-eligible egress skips MediaSelector and serves the deterministic international HLS manifest', async () => {
    const fetchMock = vi.fn(async () => { throw new Error('MediaSelector must not be reached') })
    vi.stubGlobal('fetch', fetchMock)

    const { result, error } = await resolveLive({ feed: 'ww', degraded: true, basis: 'probe_non_gb' })

    expect(error).toBeUndefined()
    expect(result.tier).toBe('tier2')
    expect(result.stream_url).toBe(WW_DETERMINISTIC)
    expect(fetchMock).not.toHaveBeenCalled()
    expectTierOrder('win')
    expectNoBrowserOrRssWork()
  })

  // spec: content-resolution/live-radio-tier-order-uses-url-producing-tier-2-first
  it('live radio with no usable Tier 2 URL returns tier_exhausted 422 with the Tier 2 failure in tried and no Tier 3 fallback', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response('boom', { status: 500 })))

    const { result, error } = await resolveLive()

    expect(result).toBeUndefined()
    expect(error).toBeInstanceOf(ResolverError)
    expect(error.kind).toBe('tier_exhausted')
    expect(error.status).toBe(422)
    expect(error.tried).toHaveLength(1)
    expect(error.tried[0].tier).toBe('tier2')
    expect(typeof error.tried[0].reason).toBe('string')
    expect(error.tried[0].reason.length).toBeGreaterThan(0)
    expectTierOrder('miss')
    expectNoBrowserOrRssWork()
  })
})
