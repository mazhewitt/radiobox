/**
 * Upstream bad data returns HTTP 502 (content-resolution-service).
 *
 * MediaSelector is the only thing faked: `fetch` is stubbed per case and the
 * real tier-2 module, the real Resolver cascade and the real /resolve route
 * run on top of it. Each case is checked at both levels:
 *   - the tier itself fails with upstream_bad / 502 and a message naming
 *     MediaSelector;
 *   - POST /resolve answers 422 tier_exhausted whose tier2 `tried` entry
 *     carries that same upstream message.
 */
import Fastify from 'fastify'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { resolveOnDemand, resolveLiveViaMediaSelector } from '../../src/tiers/tier2MediaSelector.js'
import { createResolver } from '../../src/resolver/index.js'
import { registerResolveRoute } from '../../src/resolveRoute.js'
import { decideLiveFeed } from '../../src/liveFeedDecision.js'
import { ResolverError } from '../../src/types.js'

vi.mock('../../src/browser.js', () => ({
  maybeScheduleBrowserRecovery: vi.fn(() => null),
  scheduleBrowserRecoveryExit: vi.fn(() => {}),
}))

interface UpstreamCase {
  name: string
  response: () => Response
}

const CASES: UpstreamCase[] = [
  {
    name: 'a 5xx',
    response: () => new Response('upstream exploded', { status: 503 }),
  },
  {
    name: 'an empty media list',
    response: () => new Response(JSON.stringify({ media: [] }), {
      status: 200,
      headers: { 'content-type': 'application/json' },
    }),
  },
  {
    name: 'a malformed body',
    response: () => new Response('<html>not json', {
      status: 200,
      headers: { 'content-type': 'application/json' },
    }),
  },
]

function stubMediaSelector(c: UpstreamCase) {
  const fetchMock = vi.fn(async (input: string | URL | Request) => {
    const url = String(input instanceof Request ? input.url : input)
    if (!url.includes('mediaselector')) throw new Error(`unexpected fetch ${url}`)
    return c.response()
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

function buildApp() {
  const ready = { connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' }
  const resolver = createResolver({
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn((name: string) => (name === 'Radio 4' ? 'bbc_radio_fourfm' : null)),
    getVpnReadiness: vi.fn(async () => ready),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
    getLiveFeedDecision: vi.fn(async () => decideLiveFeed(ready, null, 0, Date.now())),
  } as any)
  const app = Fastify()
  registerResolveRoute(app, { resolver })
  return app
}

async function tierError(run: () => Promise<unknown>): Promise<ResolverError> {
  try {
    await run()
  } catch (error) {
    expect(error).toBeInstanceOf(ResolverError)
    return error as ResolverError
  }
  throw new Error('tier did not fail')
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('MediaSelector bad data → upstream_bad 502 → tier_exhausted 422', () => {
  for (const c of CASES) {
    // spec: content-resolution-service/upstream-bad-data-returns-http-502
    it(`MediaSelector returning ${c.name} fails the tier with upstream_bad 502 naming MediaSelector`, async () => {
      for (const run of [
        () => resolveOnDemand('p0abcdef', 'Some Episode'),
        () => resolveLiveViaMediaSelector('bbc_radio_fourfm', 'Radio 4'),
      ]) {
        const fetchMock = stubMediaSelector(c)
        const err = await tierError(run)
        expect(fetchMock).toHaveBeenCalled()
        expect(err.kind).toBe('upstream_bad')
        expect(err.status).toBe(502)
        expect(err.message).toMatch(/^MediaSelector /)
      }
    })

    // spec: content-resolution-service/upstream-bad-data-returns-http-502
    it(`MediaSelector returning ${c.name} makes POST /resolve answer 422 tier_exhausted carrying the upstream message`, async () => {
      stubMediaSelector(c)
      const tierMessage = (await tierError(() => resolveLiveViaMediaSelector('bbc_radio_fourfm', 'Radio 4'))).message

      stubMediaSelector(c)
      const app = buildApp()
      const res = await app.inject({
        method: 'POST',
        url: '/resolve',
        payload: { kind: 'live_radio', name: 'Radio 4' },
      })
      await app.close()

      expect(res.statusCode).toBe(422)
      const body = res.json()
      expect(body.error.kind).toBe('tier_exhausted')
      const tier2 = (body.error.tried as Array<{ tier: string; reason: string }>).find(t => t.tier === 'tier2')
      expect(tier2).toBeDefined()
      expect(tier2!.reason).toBe(tierMessage)
      expect(tier2!.reason).toMatch(/MediaSelector/)
    })
  }
})
