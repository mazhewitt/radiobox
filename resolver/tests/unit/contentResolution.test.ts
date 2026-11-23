/**
 * content-resolution scenarios proven through the real Fastify routes and the
 * real resolver cascade (`createResolver`). Only the leaf I/O is stubbed: the
 * merged search, the tier1 RSS fetch, MediaSelector, the browser VPID extractor
 * and playback. The Programmes JSON lookup (`brandEpisode.ts`) is NOT mocked,
 * so "no /programmes request" is asserted on the global `fetch` it would use.
 *
 * Spans are captured the way production scopes them: an onRequest hook runs
 * each request inside `runWithTurnId` with a capturing log sink.
 */
import Fastify, { type FastifyInstance } from 'fastify'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { runWithTurnId } from '../../src/span.js'
import { decideLiveFeed } from '../../src/liveFeedDecision.js'
import type { Candidate } from '../../src/resolver/vpidExtraction.js'
import type { MergedResult } from '../../src/mergedSearch.js'

// ── module mocks (leaf I/O only) ─────────────────────────────────────────────

vi.mock('../../src/tiers/tier1Rss.js', () => ({
  resolvePodcast: vi.fn(),
}))

vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({
  resolveLiveRadio: vi.fn(),
  resolveOnDemand: vi.fn(),
}))

vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  resolveOnDemand: vi.fn(),
}))

vi.mock('../../src/mergedSearch.js', () => ({
  mergedAudioSearch: vi.fn(),
}))

vi.mock('../../src/playback.js', () => ({
  startPlayback: vi.fn(async (contentRef: any) => ({
    state: 'playing',
    title: contentRef.title,
    source: contentRef.source,
    startedAt: '2026-05-20T00:00:00Z',
  })),
  pausePlayback: vi.fn(),
  unpausePlayback: vi.fn(),
  stopPlayback: vi.fn(),
  getState: vi.fn(() => ({ state: 'playing', title: 'Desert Island Discs', source: 'tier1', startedAt: '2026-05-20T00:00:00Z' })),
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
  duckPlayback: vi.fn(),
  restorePlayback: vi.fn(),
  seekPlayback: vi.fn(),
}))

vi.mock('../../src/zone.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/zone.js')>()),
  prepareZoneForPlayback: vi.fn(async () => {}),
}))

vi.mock('../../src/firstPlaying.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/firstPlaying.js')>()),
  waitForPlayingOrError: vi.fn(async () => ({ state: 'playing', title: 'Desert Island Discs', startedAt: '2026-05-20T00:00:00Z' })),
}))

vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' })),
}))

vi.mock('../../src/schedules.js', () => ({
  fetchSchedule: vi.fn(),
}))

import { mergedAudioSearch } from '../../src/mergedSearch.js'
import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { resolveOnDemand as t2OnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveOnDemand as vpidExtract } from '../../src/resolver/vpidExtraction.js'
import { startPlayback } from '../../src/playback.js'
import { createResolver, type Resolver } from '../../src/resolver/index.js'
import { registerResolveRoute } from '../../src/resolveRoute.js'
import { registerPlayRoute } from '../../src/playRoute.js'

// ── harness ──────────────────────────────────────────────────────────────────

interface CapturedSpan {
  url: string
  stage: string
  attrs: Record<string, unknown>
  ok: boolean
}

function buildRealResolver(): Resolver {
  const readiness = { connected: true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z' }
  return createResolver({
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: vi.fn(async () => readiness),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    getLiveFeedDecision: vi.fn(async () => decideLiveFeed(readiness, null, 0, Date.now())),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
  })
}

/** One app, one resolver instance, every route under test registered on it. */
function buildApp(resolver: Resolver): { app: FastifyInstance; spans: CapturedSpan[] } {
  const spans: CapturedSpan[] = []
  const app = Fastify()
  app.addHook('onRequest', (req, _reply, done) => {
    const url = req.url
    const log = {
      info: (obj: Record<string, unknown>) => {
        if (obj.schema === 'radiobox.span/v1') {
          spans.push({
            url,
            stage: obj.stage as string,
            // Snapshot at emit time, as a real transport does.
            attrs: JSON.parse(JSON.stringify(obj.attrs ?? {})),
            ok: obj.ok as boolean,
          })
        }
      },
    }
    runWithTurnId('test-turn', 'self', log, done)
  })
  registerResolveRoute(app, { resolver })
  registerPlayRoute(app, { resolver })
  return { app, spans }
}

function tierSpans(spans: CapturedSpan[], url: string): Array<Pick<CapturedSpan, 'stage' | 'attrs' | 'ok'>> {
  return spans
    .filter(s => s.url === url && s.stage.startsWith('resolver.tier'))
    .map(({ stage, attrs, ok }) => ({ stage, attrs, ok }))
}

function merged(overrides: Partial<MergedResult>): MergedResult {
  return {
    candidates: [],
    rankPathPre: 'merged',
    tier1Count: 0,
    tier3Count: 0,
    tier3BrandsProbed: 0,
    tier3BrandsPromoted: 0,
    shortCircuitedTier3: false,
    chosenProgrammeId: null,
    ...overrides,
  } as MergedResult
}

const DID_TIER1 = { programme_id: 'b006qnmr', title: 'Desert Island Discs', href: '/sounds/brand/b006qnmr', source: 'tier1' }
const DID_TIER3 = { programme_id: 'm0028y0m', title: 'Desert Island Discs', href: '/sounds/play/m0028y0m', source: 'tier3' }

let fetchSpy: ReturnType<typeof vi.spyOn>

beforeEach(() => {
  vi.clearAllMocks()
  // Any real network call is a test failure in disguise: answer 404 and record it.
  fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async () => new Response('not found', { status: 404 }))
})

afterEach(() => {
  fetchSpy.mockRestore()
})

function programmesRequests(): string[] {
  return fetchSpy.mock.calls
    .map(call => String(call[0] instanceof Request ? call[0].url : call[0]))
    .filter(url => url.includes('/programmes'))
}

// ── Both /play and /resolve invoke the same cascade ─────────────────────────

describe('/play and /resolve share one cascade', () => {
  async function playAndResolve(setup: () => void) {
    const resolver = buildRealResolver()
    const contentSpy = vi.spyOn(resolver, 'resolveContent')
    const { app, spans } = buildApp(resolver)

    setup()
    const play = await app.inject({ method: 'POST', url: '/play', payload: { kind: 'audio', name: 'Desert Island Discs' } })
    setup()
    const resolve = await app.inject({ method: 'POST', url: '/resolve', payload: { kind: 'audio', name: 'Desert Island Discs' } })
    await app.close()
    return { play, resolve, spans, contentSpy }
  }

  // spec: content-resolution/both-play-and-resolve-invoke-the-same-cascade
  it('emits identical resolver.tier* span sequences for /play and /resolve on the same warm catalog (tier1 RSS path)', async () => {
    const { play, resolve, spans, contentSpy } = await playAndResolve(() => {
      vi.mocked(mergedAudioSearch).mockResolvedValueOnce(merged({
        candidates: [DID_TIER1] as any,
        rankPathPre: 'catalog_short_circuit',
        tier1Count: 1,
        shortCircuitedTier3: true,
        chosenProgrammeId: 'b006qnmr',
      }))
      vi.mocked(resolvePodcast).mockResolvedValueOnce({
        tier: 'tier1',
        title: 'Desert Island Discs — Latest',
        stream_url: 'https://podcasts.files.bbci.co.uk/did.mp3',
        programme_id: 'b006qnmr',
        vpid: null,
        expires_at: null,
      } as any)
    })

    expect(play.statusCode).toBe(200)
    expect(resolve.statusCode).toBe(200)

    // Identical cascade entry: the same resolver method with the same query.
    expect(contentSpy).toHaveBeenCalledTimes(2)
    expect(contentSpy.mock.calls[0]).toEqual(contentSpy.mock.calls[1])
    expect(contentSpy.mock.calls[0][0]).toEqual({ kind: 'audio_search', name: 'Desert Island Discs' })

    // Same tier selection and candidate choice on both paths.
    expect(vi.mocked(resolvePodcast).mock.calls[0]).toEqual(vi.mocked(resolvePodcast).mock.calls[1])
    expect(vi.mocked(startPlayback)).toHaveBeenCalledTimes(1)

    const playTiers = tierSpans(spans, '/play')
    const resolveTiers = tierSpans(spans, '/resolve')
    expect(playTiers.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    expect(playTiers[0].attrs).toMatchObject({ outcome: 'win' })
    expect(JSON.stringify(playTiers)).toBe(JSON.stringify(resolveTiers))
  })

  // spec: content-resolution/both-play-and-resolve-invoke-the-same-cascade
  it('emits identical resolver.tier* span sequences for /play and /resolve on the tier3 → tier2 path', async () => {
    const { play, resolve, spans, contentSpy } = await playAndResolve(() => {
      vi.mocked(mergedAudioSearch).mockResolvedValueOnce(merged({
        candidates: [DID_TIER3] as any,
        tier3Count: 1,
        chosenProgrammeId: 'm0028y0m',
      }))
      vi.mocked(vpidExtract).mockResolvedValueOnce({
        vpid: 'p0abc123',
        title: 'Desert Island Discs',
        id: 'm0028y0m',
        url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
      } as any)
      vi.mocked(t2OnDemand).mockResolvedValueOnce({
        tier: 'tier2',
        title: 'Desert Island Discs',
        stream_url: 'https://vod.example/did.m3u8',
        programme_id: null,
        vpid: 'p0abc123',
        expires_at: null,
      } as any)
    })

    expect(play.statusCode).toBe(200)
    expect(resolve.statusCode).toBe(200)
    expect(contentSpy.mock.calls[0]).toEqual(contentSpy.mock.calls[1])
    expect(vi.mocked(vpidExtract).mock.calls[0][1]).toEqual(vi.mocked(vpidExtract).mock.calls[1][1])

    const playTiers = tierSpans(spans, '/play')
    const resolveTiers = tierSpans(spans, '/resolve')
    expect(playTiers.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier3', 'resolver.tier2'])
    expect(JSON.stringify(playTiers)).toBe(JSON.stringify(resolveTiers))
  })
})

// ── Candidate-list endpoint emits cascade spans for the search step ─────────

describe('POST /resolve/candidates emits exactly one span per tier for the search step', () => {
  const cases: Array<{ label: string; result: Partial<MergedResult>; tier1: object; tier3: object }> = [
    {
      label: 'tier1 win, tier3 bypassed by the deterministic-clear short-circuit',
      result: { candidates: [DID_TIER1] as any, rankPathPre: 'catalog_short_circuit', tier1Count: 1, shortCircuitedTier3: true, chosenProgrammeId: 'b006qnmr' },
      tier1: { outcome: 'win' },
      tier3: { outcome: 'skip', skip_reason: 'catalog_short_circuit' },
    },
    {
      label: 'tier1 win, tier3 win',
      result: { candidates: [DID_TIER1, DID_TIER3] as any, tier1Count: 1, tier3Count: 1 },
      tier1: { outcome: 'win' },
      tier3: { outcome: 'win' },
    },
    {
      label: 'tier1 win, tier3 miss',
      result: { candidates: [DID_TIER1] as any, tier1Count: 1, tier3Count: 0 },
      tier1: { outcome: 'win' },
      tier3: { outcome: 'miss' },
    },
    {
      label: 'tier1 miss, tier3 win',
      result: { candidates: [DID_TIER3] as any, tier1Count: 0, tier3Count: 1 },
      tier1: { outcome: 'miss' },
      tier3: { outcome: 'win' },
    },
    {
      label: 'tier1 miss, tier3 miss',
      result: { candidates: [], tier1Count: 0, tier3Count: 0 },
      tier1: { outcome: 'miss' },
      tier3: { outcome: 'miss' },
    },
  ]

  for (const c of cases) {
    // spec: content-resolution/candidate-list-endpoint-emits-cascade-spans-for-the-search-step
    it(`${c.label}: tier1/tier3 outcomes follow the merged result and tier2 skips with search_only`, async () => {
      vi.mocked(mergedAudioSearch).mockResolvedValueOnce(merged(c.result))
      const { app, spans } = buildApp(buildRealResolver())

      const res = await app.inject({ method: 'POST', url: '/resolve/candidates', payload: { name: 'Desert Island Discs' } })
      await app.close()

      expect(res.statusCode).toBe(200)
      expect(res.json().candidates).toHaveLength((c.result.candidates ?? []).length)

      const tiers = tierSpans(spans, '/resolve/candidates')
      for (const stage of ['resolver.tier1', 'resolver.tier2', 'resolver.tier3']) {
        expect(tiers.filter(s => s.stage === stage)).toHaveLength(1)
      }
      const byStage = (stage: string) => tiers.find(s => s.stage === stage)!.attrs
      expect(byStage('resolver.tier1')).toEqual({ ...c.tier1, turn_id_origin: 'self' })
      expect(byStage('resolver.tier2')).toEqual({ outcome: 'skip', skip_reason: 'search_only', turn_id_origin: 'self' })
      expect(byStage('resolver.tier3')).toEqual({ ...c.tier3, turn_id_origin: 'self' })
      // The candidate-list path never calls MediaSelector.
      expect(vi.mocked(t2OnDemand)).not.toHaveBeenCalled()
    })
  }
})

// ── Non-brand candidates are untouched ──────────────────────────────────────

describe('POST /resolve/chosen with a non-brand candidate issues no /programmes request', () => {
  for (const href of ['/sounds/play/m0028y0m', '/sounds/series/p0g0t1l9']) {
    // spec: content-resolution/non-brand-candidates-are-untouched
    it(`${href}: resolves through the browser extractor and MediaSelector without a /programmes request`, async () => {
      const candidate: Candidate = { programme_id: href.split('/').pop()!, title: 'Desert Island Discs', href, source: 'tier3' } as Candidate
      vi.mocked(vpidExtract).mockResolvedValueOnce({
        vpid: 'p0abc123',
        title: 'Desert Island Discs',
        id: candidate.programme_id,
        url: `https://www.bbc.co.uk${href}`,
      } as any)
      vi.mocked(t2OnDemand).mockResolvedValueOnce({
        tier: 'tier2',
        title: 'Desert Island Discs',
        stream_url: 'https://vod.example/did.m3u8',
        programme_id: null,
        vpid: 'p0abc123',
        expires_at: null,
      } as any)
      const { app, spans } = buildApp(buildRealResolver())

      const res = await app.inject({ method: 'POST', url: '/resolve/chosen', payload: candidate })
      await app.close()

      expect(programmesRequests()).toEqual([])
      // Resolution proceeds as it always has: browser VPID → MediaSelector.
      expect(res.statusCode).toBe(200)
      expect(res.json()).toMatchObject({ tier: 'tier2', stream_url: 'https://vod.example/did.m3u8', programme_id: candidate.programme_id, episode_pid: null })
      expect(vi.mocked(vpidExtract)).toHaveBeenCalledTimes(1)
      expect(vi.mocked(vpidExtract).mock.calls[0][1]).toMatchObject({ href })
      expect(vi.mocked(t2OnDemand)).toHaveBeenCalledWith('p0abc123', 'Desert Island Discs')
      const tiers = tierSpans(spans, '/resolve/chosen')
      expect(tiers.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier3', 'resolver.tier2'])
      expect(tiers[0].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'tier3_candidate' })
      expect(tiers[1].attrs).toMatchObject({ outcome: 'win', vpid_source: 'browser' })
      expect(tiers[1].attrs).not.toHaveProperty('brand_json')
      expect(tiers[2].attrs).toMatchObject({ outcome: 'win' })
    })
  }

  // spec: content-resolution/non-brand-candidates-are-untouched
  it('a source:"tier1" candidate (even with a brand href) resolves via RSS without a /programmes request', async () => {
    vi.mocked(resolvePodcast).mockResolvedValueOnce({
      tier: 'tier1',
      title: 'Desert Island Discs — Latest',
      stream_url: 'https://podcasts.files.bbci.co.uk/did.mp3',
      programme_id: 'b006qnmr',
      vpid: null,
      expires_at: null,
    } as any)
    const { app, spans } = buildApp(buildRealResolver())

    const res = await app.inject({ method: 'POST', url: '/resolve/chosen', payload: DID_TIER1 })
    await app.close()

    expect(programmesRequests()).toEqual([])
    expect(res.statusCode).toBe(200)
    expect(res.json()).toMatchObject({ tier: 'tier1', stream_url: 'https://podcasts.files.bbci.co.uk/did.mp3' })
    expect(vi.mocked(resolvePodcast)).toHaveBeenCalledWith('b006qnmr', 'Desert Island Discs', undefined)
    expect(vi.mocked(vpidExtract)).not.toHaveBeenCalled()
    const tiers = tierSpans(spans, '/resolve/chosen')
    expect(tiers.map(s => s.stage)).toEqual(['resolver.tier1', 'resolver.tier2', 'resolver.tier3'])
    expect(tiers[0].attrs).toMatchObject({ outcome: 'win' })
    expect(tiers[1].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'tier1_path' })
    expect(tiers[2].attrs).toMatchObject({ outcome: 'skip', skip_reason: 'tier1_path' })
  })
})
