/**
 * content-resolution-service: live radio never falls back to a browser.
 *
 * A Tier 2 live-radio failure for a known station ends the turn as a 422
 * `tier_exhausted` with the Tier 2 reason in `tried`: no Tier 3 browser
 * resolution, the tier3 span skipped with `live_radio_no_tier3`, and no retry
 * beyond /play's own WW fallback (which only follows a failed UK *play*, not a
 * failed resolution). An unknown station is a definitive 404 `unknown_entity`
 * before any tier runs.
 *
 * Real cascade (createResolver) behind the real /play route; only the tier
 * modules and the browser are stubbed, so any tier or browser attempt shows.
 */
import Fastify from 'fastify'
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('../../src/tiers/tier1Rss.js', () => ({ resolvePodcast: vi.fn() }))
vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({ resolveLiveRadio: vi.fn(), resolveOnDemand: vi.fn() }))
vi.mock('../../src/resolver/vpidExtraction.js', () => ({ resolveOnDemand: vi.fn(), searchCandidates: vi.fn() }))
vi.mock('../../src/mergedSearch.js', () => ({ mergedAudioSearch: vi.fn() }))
vi.mock('../../src/resolver/brandEpisode.js', () => ({ resolveBrandEpisodeVpid: vi.fn() }))

import { runWithTurnId } from '../../src/span.js'
import { ResolverError } from '../../src/types.js'
import { registerPlayRoute } from '../../src/playRoute.js'
import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { resolveLiveRadio as t2Live, resolveOnDemand as t2OnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveOnDemand as browserOnDemand, searchCandidates } from '../../src/resolver/vpidExtraction.js'
import { mergedAudioSearch } from '../../src/mergedSearch.js'
import { resolveBrandEpisodeVpid } from '../../src/resolver/brandEpisode.js'
import { createResolver } from '../../src/resolver/index.js'

const TIER2_REASON = 'MediaSelector returned an unexpected response for bbc_radio_fourfm'

function deps() {
  return {
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' as const })),
    resolveStationId: vi.fn((n: string) => (n === 'Radio 4' ? 'bbc_radio_fourfm' : null)),
    getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' })),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }) as any),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
  }
}

function expectNoOtherTierOrBrowser(d: ReturnType<typeof deps>) {
  expect(d.getPage).not.toHaveBeenCalled()
  expect(browserOnDemand).not.toHaveBeenCalled()
  expect(searchCandidates).not.toHaveBeenCalled()
  expect(mergedAudioSearch).not.toHaveBeenCalled()
  expect(resolveBrandEpisodeVpid).not.toHaveBeenCalled()
  expect(resolvePodcast).not.toHaveBeenCalled()
  expect(t2OnDemand).not.toHaveBeenCalled()
}

async function postPlay(d: ReturnType<typeof deps>, name: string) {
  const resolver = createResolver(d)
  vi.spyOn(resolver, 'resolveContent')
  const app = Fastify()
  registerPlayRoute(app, { resolver })
  await app.ready()
  const res = await app.inject({ method: 'POST', url: '/play', payload: { kind: 'live_radio', name } })
  await app.close()
  return { res, resolver }
}

beforeEach(() => {
  vi.clearAllMocks()
})

describe('content-resolution-service: Tier 2 live-radio failure does not fall back to Tier 3', () => {
  for (const [label, err] of [
    ['network error', new Error('fetch failed: ECONNRESET')],
    ['geo-block', new ResolverError('upstream_bad', 502,'MediaSelector geo-blocked bbc_radio_fourfm')],
    ['unexpected MediaSelector response', new ResolverError('upstream_bad', 502, TIER2_REASON)],
  ] as const) {
    // spec: content-resolution-service/tier-2-failure-for-live-radio-does-not-fall-back-to-tier-3
    it(`emits the tier3 span as skip live_radio_no_tier3 and never touches the browser (${label})`, async () => {
      vi.mocked(t2Live).mockRejectedValue(err)
      const d = deps()
      const spans: Array<{ stage: string; attrs: Record<string, unknown> }> = []
      const log = {
        info: (obj: Record<string, unknown>) => {
          if (obj.schema === 'radiobox.span/v1') spans.push(JSON.parse(JSON.stringify({ stage: obj.stage, attrs: obj.attrs })))
        },
      }
      const error = await new Promise<unknown>((resolve) => {
        runWithTurnId('t', 'inherited', log, () => {
          createResolver(d).resolveContent({ kind: 'live_radio', name: 'Radio 4' }).then(
            () => resolve(new Error('expected a failure')), resolve)
        })
      })

      expect(error).toBeInstanceOf(ResolverError)
      expect((error as ResolverError).kind).toBe('tier_exhausted')
      expect((error as ResolverError).status).toBe(422)
      const tier3 = spans.filter(s => s.stage === 'resolver.tier3')
      expect(tier3).toHaveLength(1)
      expect(tier3[0].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'live_radio_no_tier3' })
      expect(t2Live).toHaveBeenCalledTimes(1)
      expectNoOtherTierOrBrowser(d)
    })
  }

  // spec: content-resolution-service/tier-2-failure-for-live-radio-does-not-fall-back-to-tier-3
  it('POST /play answers 422 tier_exhausted with the Tier 2 reason in tried, with no retry', async () => {
    vi.mocked(t2Live).mockRejectedValue(new ResolverError('upstream_bad', 502, TIER2_REASON))
    const d = deps()
    const { res, resolver } = await postPlay(d, 'Radio 4')

    expect(res.statusCode).toBe(422)
    const body = res.json()
    expect(body.error.kind).toBe('tier_exhausted')
    expect(body.error.tried).toEqual([{ tier: 'tier2', reason: TIER2_REASON }])
    // A failed resolution is not a failed UK play: /play's one-shot WW
    // fallback does not fire, and nothing else retries.
    expect(resolver.resolveContent).toHaveBeenCalledTimes(1)
    expect(resolver.resolveContent).toHaveBeenCalledWith({ kind: 'live_radio', name: 'Radio 4' })
    expect(t2Live).toHaveBeenCalledTimes(1)
    expectNoOtherTierOrBrowser(d)
  })
})

describe('content-resolution-service: definitive not found does not trigger fallback', () => {
  // spec: content-resolution-service/definitive-not-found-does-not-trigger-fallback
  it('POST /play for an unknown station answers 404 unknown_entity and attempts no tier or browser search', async () => {
    const d = deps()
    const { res } = await postPlay(d, 'Station Xyzzy')

    expect(res.statusCode).toBe(404)
    const body = res.json()
    expect(body.error.kind).toBe('unknown_entity')
    expect(typeof body.error.message).toBe('string')
    expect(body.error.message.length).toBeGreaterThan(0)
    expect(d.resolveStationId).toHaveBeenCalledWith('Station Xyzzy')
    expect(t2Live).not.toHaveBeenCalled()
    expect(d.getLiveFeedDecision).not.toHaveBeenCalled()
    expect(d.getCookieHeader).not.toHaveBeenCalled()
    expectNoOtherTierOrBrowser(d)
  })
})
