/**
 * content-resolution-service: the resolver gates on-demand Tier 2/3 on its own
 * in-netns VPN readiness (introspective, never a call back to the
 * orchestrator), surfaces a failed gate as a typed 503, and keeps serving
 * Tier 1 (RSS) while the VPN is down. Driven through the real `/resolve`
 * routes and the real cascade; only the tier implementations are stubbed.
 */
import Fastify, { type FastifyInstance } from 'fastify'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('../../src/tiers/tier1Rss.js', () => ({
  resolvePodcast: vi.fn(),
}))

vi.mock('../../src/tiers/tier2MediaSelector.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/tiers/tier2MediaSelector.js')>()),
  resolveLiveRadio: vi.fn(),
  resolveOnDemand: vi.fn(),
}))

vi.mock('../../src/resolver/brandEpisode.js', () => ({
  resolveBrandEpisodeVpid: vi.fn(),
}))

vi.mock('../../src/mergedSearch.js', () => ({
  mergedAudioSearch: vi.fn(),
}))

import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { resolveOnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveBrandEpisodeVpid } from '../../src/resolver/brandEpisode.js'
import { createResolver } from '../../src/resolver/index.js'
import { registerResolveRoute } from '../../src/resolveRoute.js'
import { clearVpnCache, getVpnReadiness } from '../../src/vpn.js'
import { decideLiveFeed } from '../../src/liveFeedDecision.js'
import type { VpnReadiness } from '../../src/vpn.js'

const TIER3_CANDIDATE = { programme_id: 'b006qykl', title: 'In Our Time', href: '/sounds/brand/b006qykl', source: 'tier3' }
const TIER1_CANDIDATE = { programme_id: 'p02nrss1', title: 'More or Less', href: '/sounds/brand/p02nrss1', source: 'tier1' }

function buildApp(readiness: VpnReadiness): { app: FastifyInstance; getVpnReadiness: ReturnType<typeof vi.fn> } {
  const vpn = vi.fn(async () => readiness)
  const resolver = createResolver({
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: vpn,
    getCookieHeader: vi.fn(async () => 'session=stub'),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
    getLiveFeedDecision: vi.fn(async () => decideLiveFeed(readiness, null, 0, Date.now())),
  } as any)
  const app = Fastify({ logger: false })
  registerResolveRoute(app, { resolver })
  return { app, getVpnReadiness: vpn }
}

const fetchSpy = vi.fn(async () => { throw new Error('unexpected network call') })

beforeEach(() => {
  vi.clearAllMocks()
  vi.stubGlobal('fetch', fetchSpy)
  vi.mocked(resolvePodcast).mockResolvedValue({
    tier: 'tier1',
    title: 'More or Less',
    stream_url: 'https://example.invalid/mol.mp3',
    programme_id: 'p02nrss1',
    vpid: null,
    expires_at: null,
  } as any)
  vi.mocked(resolveBrandEpisodeVpid).mockResolvedValue({ vpid: 'p0vpid01', title: 'In Our Time', episodePid: 'm000ep01' } as any)
  vi.mocked(resolveOnDemand).mockResolvedValue({
    tier: 'tier2',
    title: 'In Our Time',
    stream_url: 'https://example.invalid/iot.m3u8',
    programme_id: 'b006qykl',
    vpid: 'p0vpid01',
    expires_at: null,
  } as any)
})

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('content-resolution-service: Gluetun not connected blocks on-demand', () => {
  const DOWN_CASES: Array<[string, VpnReadiness]> = [
    ['probe failed', { connected: false, detected_country: null, last_check: '2026-11-23T00:00:00Z', reason: 'check_failed' }],
    ['non-GB exit', { connected: true, detected_country: 'US', last_check: '2026-11-23T00:00:00Z' }],
  ]

  for (const [label, readiness] of DOWN_CASES) {
    // spec: content-resolution-service/gluetun-is-not-connected-and-on-demand-is-blocked
    it(`on-demand /resolve is 503 vpn_unavailable and Tier 1 RSS is still served (${label})`, async () => {
      const { app } = buildApp(readiness)

      for (const req of [
        { url: '/resolve/chosen', payload: TIER3_CANDIDATE },
        { url: '/resolve', payload: { kind: 'audio', name: 'In Our Time' } },
      ]) {
        const res = await app.inject({ method: 'POST', ...req })
        expect(res.statusCode).toBe(503)
        const body = res.json()
        expect(body.error.kind).toBe('vpn_unavailable')
        expect(typeof body.error.message).toBe('string')
        expect(body.error.message.length).toBeGreaterThan(0)
      }
      expect(resolveBrandEpisodeVpid).not.toHaveBeenCalled()
      expect(resolveOnDemand).not.toHaveBeenCalled()

      const tier1 = await app.inject({ method: 'POST', url: '/resolve/chosen', payload: TIER1_CANDIDATE })
      expect(tier1.statusCode).toBe(200)
      expect(tier1.json()).toMatchObject({ tier: 'tier1', stream_url: 'https://example.invalid/mol.mp3' })
      expect(resolvePodcast).toHaveBeenCalledTimes(1)
      await app.close()
    })
  }
})

describe('content-resolution-service: Gluetun connected lets Tier 2/3 proceed', () => {
  // spec: content-resolution-service/gluetun-is-connected-and-tier-2-3-proceeds
  it('attempts the requested tier on a GB exit without calling back to the orchestrator', async () => {
    const { app, getVpnReadiness: vpn } = buildApp({ connected: true, detected_country: 'GB', last_check: '2026-11-23T00:00:00Z' })

    const res = await app.inject({ method: 'POST', url: '/resolve/chosen', payload: TIER3_CANDIDATE })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toMatchObject({ tier: 'tier2', stream_url: 'https://example.invalid/iot.m3u8', vpid: 'p0vpid01' })
    expect(vpn).toHaveBeenCalled()
    expect(resolveBrandEpisodeVpid).toHaveBeenCalledWith('b006qykl')
    expect(resolveOnDemand).toHaveBeenCalled()
    // The gate is introspective: no outbound HTTP at all, so no orchestrator health call.
    expect(fetchSpy).not.toHaveBeenCalled()
    await app.close()
  })

  // spec: content-resolution-service/gluetun-is-connected-and-tier-2-3-proceeds
  it('caches the in-netns geo-IP probe for ~10s', async () => {
    clearVpnCache()
    const probe = vi.fn(async () => new Response(
      JSON.stringify({ 'X-Country': 'gb', 'X-Ip_is_uk_combined': 'yes' }),
      { status: 200, headers: { 'content-type': 'application/json' } },
    ))
    vi.stubGlobal('fetch', probe)
    const t0 = 1_800_000_000_000

    expect(await getVpnReadiness(t0)).toMatchObject({ connected: true, detected_country: 'GB' })
    await getVpnReadiness(t0 + 9_000)
    expect(probe).toHaveBeenCalledTimes(1)
    expect(String((probe.mock.calls[0] as unknown[])[0])).not.toMatch(/orchestrator|:8080/)

    await getVpnReadiness(t0 + 10_500)
    expect(probe).toHaveBeenCalledTimes(2)
    clearVpnCache()
  })
})
