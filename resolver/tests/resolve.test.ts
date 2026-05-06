import Fastify from 'fastify'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { registerResolveRoute } from '../src/resolveRoute.js'
import { startTestServer } from './helpers/server.js'
import { ResolverError } from '../src/types.js'

vi.mock('../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-04-27T12:00:00Z' })),
}))

vi.mock('../src/browser.js', () => ({
  getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
  getPage: vi.fn(async () => ({ goto: vi.fn(async () => undefined) })),
  getContext: vi.fn(async () => ({ cookies: vi.fn(async () => [{ name: 'BBC-SESSION', value: 'abc' }]) })),
  maybeScheduleBrowserRecovery: vi.fn(() => null),
  scheduleBrowserRecoveryExit: vi.fn(() => {}),
}))

vi.mock('../src/auth.js', () => ({
  handleLoginRedirect: vi.fn(async () => false),
}))

vi.mock('../src/catalog.js', () => ({
  resolveStationId: vi.fn((name: string) => name === 'radio4' ? 'bbc_radio_fourfm' : null),
  resolvePodcastId: vi.fn((name: string) => name === 'in our time' ? 'b006qykl' : null),
  getBrandLabel: vi.fn((pid: string) => pid === 'b006qykl' ? 'In Our Time' : null),
}))

vi.mock('../src/tiers/tier1Rss.js', () => ({
  resolvePodcast: vi.fn(async () => ({
    tier: 'tier1',
    title: 'in our time - episode',
    stream_url: 'https://podcasts.files.bbci.co.uk/p0xyz123.mp3',
    programme_id: 'b006qykl',
    vpid: null,
    expires_at: null,
  })),
}))

vi.mock('../src/tiers/tier2MediaSelector.js', () => ({
  resolveLiveRadio: vi.fn(async () => ({
    tier: 'tier2',
    title: 'radio4',
    stream_url: 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.mpd',
    programme_id: null,
    vpid: null,
    expires_at: null,
  })),
  resolveLiveViaMediaSelector: vi.fn(async () => ({
    tier: 'tier3',
    title: 'radio4',
    stream_url: 'https://example.invalid/live.m3u8',
    programme_id: null,
    vpid: 'bbc_radio_fourfm',
    expires_at: null,
  })),
  resolveOnDemand: vi.fn(async () => ({
    tier: 'tier3',
    title: 'Desert Island Discs',
    stream_url: 'https://example.invalid/ondemand.m3u8',
    programme_id: null,
    vpid: 'b01b8xkp',
    expires_at: null,
  })),
}))

vi.mock('../src/resolver.js', () => ({
  searchCandidates: vi.fn(async () => ([{
    programme_id: 'm0028y0m',
    title: 'Desert Island Discs',
    href: '/sounds/play/m0028y0m',
  }])),
  resolveOnDemand: vi.fn(async () => ({
    title: 'Desert Island Discs',
    id: 'm0028y0m',
    vpid: 'b01b8xkp',
    url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
  })),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

describe('POST /resolve', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  async function makeServer() {
    const app = Fastify()
    registerResolveRoute(app)
    return startTestServer(app)
  }

  it('resolves live_radio with tier2 success response', async () => {
    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/resolve`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'radio4' }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.tier).toBe('tier2')
    expect(body.stream_url).toContain('/bbc_radio_fourfm.mpd')

    await server.close()
  })

  it('returns validation error for malformed request body', async () => {
    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/resolve`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio' }),
    })

    expect(response.status).toBe(400)
    const body = await response.json()
    expect(body.message).toContain('must have required property')

    await server.close()
  })

  it('returns tier_exhausted with tried array when Tier 1 RSS fails for a chosen candidate', async () => {
    const { resolvePodcast } = await import('../src/tiers/tier1Rss.js')
    vi.mocked(resolvePodcast).mockRejectedValueOnce(new ResolverError('upstream_bad', 502, 'rss failed'))

    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/resolve/chosen`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        programme_id: 'b006qykl',
        title: 'In Our Time',
        href: '/sounds/brand/b006qykl',
        source: 'tier1',
      }),
    })

    expect(response.status).toBe(422)
    const body = await response.json()
    expect(body.error.kind).toBe('tier_exhausted')
    expect(Array.isArray(body.error.tried)).toBe(true)
    expect(body.error.tried.length).toBeGreaterThanOrEqual(1)

    await server.close()
  })

  it('returns vpn_unavailable when geo check is not GB', async () => {
    const { getVpnReadiness } = await import('../src/vpn.js')
    vi.mocked(getVpnReadiness).mockResolvedValueOnce({
      connected: false,
      detected_country: null,
      last_check: '2026-04-27T12:00:00Z',
      reason: 'check_failed',
    })

    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/resolve`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ kind: 'live_radio', name: 'radio4' }),
    })

    expect(response.status).toBe(503)
    const body = await response.json()
    expect(body.error.kind).toBe('vpn_unavailable')

    await server.close()
  })

  // 9.4a — Tier 3 selectionunavailable triggers cookie-refresh retry (same tier, NOT Tier 1 fallback)
  it('9.4a: retries Tier 3 on selectionunavailable after cookie refresh — does NOT re-attempt Tier 1', async () => {
    const { resolveOnDemand: resolveOnDemandTier2 } = await import('../src/tiers/tier2MediaSelector.js')
    vi.mocked(resolveOnDemandTier2)
      .mockRejectedValueOnce(new ResolverError('upstream_bad', 502, 'MediaSelector returned selectionunavailable for b01b8xkp'))
      .mockResolvedValueOnce({
        tier: 'tier3',
        title: 'Desert Island Discs',
        stream_url: 'https://example.invalid/ondemand-retry.m3u8',
        programme_id: null,
        vpid: 'b01b8xkp',
        expires_at: null,
      })

    const { resolvePodcast } = await import('../src/tiers/tier1Rss.js')
    const { handleLoginRedirect } = await import('../src/auth.js')

    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/resolve/chosen`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        programme_id: 'm0028y0m',
        title: 'Desert Island Discs',
        href: '/sounds/play/m0028y0m',
        source: 'tier3',
      }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.stream_url).toContain('ondemand-retry.m3u8')
    // Cookie refresh triggered a same-tier second attempt
    expect(resolveOnDemandTier2).toHaveBeenCalledTimes(2)
    expect(handleLoginRedirect).toHaveBeenCalled()
    // Decision 3: Tier 1 RSS was NOT invoked as a fallback
    expect(resolvePodcast).not.toHaveBeenCalled()

    await server.close()
  })

  // 9.4b — Tier 1 chosen candidate uses RSS path and never calls MediaSelector
  it('9.4b: Tier 1 chosen candidate resolves via RSS and never calls MediaSelector', async () => {
    const { resolveOnDemand: resolveOnDemandTier2 } = await import('../src/tiers/tier2MediaSelector.js')
    const { resolvePodcast } = await import('../src/tiers/tier1Rss.js')

    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/resolve/chosen`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        programme_id: 'b006qykl',
        title: 'In Our Time',
        href: '/sounds/brand/b006qykl',
        source: 'tier1',
      }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.tier).toBe('tier1')
    // RSS path was used
    expect(resolvePodcast).toHaveBeenCalledWith('b006qykl', 'In Our Time')
    // MediaSelector was never called
    expect(resolveOnDemandTier2).not.toHaveBeenCalled()

    await server.close()
  })
})

describe('POST /resolve/candidates', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  async function makeServer() {
    const app = Fastify()
    registerResolveRoute(app)
    return startTestServer(app)
  }

  it('returns candidate list from searchCandidates without driving a real browser', async () => {
    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/resolve/candidates`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ name: 'Desert Island Discs' }),
    })

    expect(response.status).toBe(200)
    const body = await response.json()
    expect(body.query).toBe('Desert Island Discs')
    expect(Array.isArray(body.candidates)).toBe(true)
    expect(body.candidates[0]).toMatchObject({
      programme_id: 'm0028y0m',
      title: 'Desert Island Discs',
      href: '/sounds/play/m0028y0m',
    })

    await server.close()
  })

  it('returns 400 when name is missing', async () => {
    const server = await makeServer()
    const response = await fetch(`${server.baseUrl}/resolve/candidates`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({}),
    })

    expect(response.status).toBe(400)
    await server.close()
  })
})

describe('scoreTitle', () => {
  // Import the helper directly to unit-test it
  let scoreTitle: (query: string, title: string) => number

  beforeEach(async () => {
    const mod = await import('../src/resolveRoute.js')
    scoreTitle = mod.scoreTitle
  })

  it('returns 1.0 for identical normalised strings', () => {
    expect(scoreTitle('Desert Island Discs', 'Desert Island Discs')).toBe(1)
  })

  it('matches "the archers" against "The Archers" after stripping "the"', () => {
    // "the" is a stop word, leaving "archers" vs "archers" → 1.0
    expect(scoreTitle('the archers', 'The Archers')).toBe(1)
  })

  it('returns 0 for completely non-overlapping tokens', () => {
    expect(scoreTitle('in our time', 'Saturday Kitchen')).toBe(0)
  })

  it('partial overlap returns value between 0 and 1', () => {
    // Query has 3 tokens ("desert", "island", "music"); title only contains 2 of them
    const s = scoreTitle('desert island music', 'Desert Island Discs')
    expect(s).toBeGreaterThan(0)
    expect(s).toBeLessThan(1)
  })

  it('short single-token query "pm" matches "PM"', () => {
    expect(scoreTitle('pm', 'PM')).toBe(1)
  })
})
