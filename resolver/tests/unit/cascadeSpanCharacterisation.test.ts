/**
 * Characterisation of the tier spans every resolver path emits (R7,
 * .scratch/archive/architecture-debt-survey/08-resolver-duplication-and-seams.md).
 *
 * Each case records ONE ordered event log: every `radiobox.span/v1` line
 * (stage, attrs snapshotted at emit time the way a real transport serialises
 * them, ok) interleaved with every stubbed unit of tier work ("work:<name>").
 * The log pins span names, full attribute objects, emission order AND where
 * each span sits relative to the work it wraps. The running tier's work is
 * delayed so its span's dur_ms proves the work ran inside that span.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

import { runWithTurnId } from '../../src/span.js'
import { ResolverError } from '../../src/types.js'
import type { Candidate } from '../../src/resolver/vpidExtraction.js'

vi.mock('../../src/tiers/tier1Rss.js', () => ({ resolvePodcast: vi.fn() }))
vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({ resolveLiveRadio: vi.fn(), resolveOnDemand: vi.fn() }))
vi.mock('../../src/resolver/vpidExtraction.js', () => ({ resolveOnDemand: vi.fn() }))
vi.mock('../../src/mergedSearch.js', () => ({ mergedAudioSearch: vi.fn() }))
vi.mock('../../src/resolver/brandEpisode.js', () => ({ resolveBrandEpisodeVpid: vi.fn() }))

import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { resolveLiveRadio as t2Live, resolveOnDemand as t2OnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveOnDemand as vpidExtract } from '../../src/resolver/vpidExtraction.js'
import { mergedAudioSearch } from '../../src/mergedSearch.js'
import { resolveBrandEpisodeVpid } from '../../src/resolver/brandEpisode.js'
import { createResolver } from '../../src/resolver/index.js'

type Event = string | [string, Record<string, unknown>, boolean]

const WORK_MS = 30
let events: Event[] = []
let durs: Record<string, number>[] = []

/** A stubbed unit of tier work: logs itself, takes WORK_MS, then settles. */
function work<T>(name: string, outcome: () => T): (...args: unknown[]) => Promise<Awaited<T>> {
  return async () => {
    events.push(`work:${name}`)
    await new Promise(r => setTimeout(r, WORK_MS))
    return await outcome()
  }
}
const fail = (e: Error) => () => { throw e }

interface Opts { browserState?: string; vpnConnected?: boolean; feed?: { feed: 'uk' | 'ww'; degraded: boolean; basis: string } }

function deps(o: Opts = {}) {
  return {
    getPage: vi.fn(async () => { events.push('dep:getPage'); return {} as any }),
    getBrowserStatus: vi.fn(() => ({ state: o.browserState ?? 'ready' })),
    resolveStationId: vi.fn((n: string) => (n === 'Radio 4' ? 'bbc_radio_fourfm' : null)),
    getVpnReadiness: vi.fn(async () => ({
      connected: o.vpnConnected ?? true, detected_country: 'GB', last_check: '2026-05-20T00:00:00Z',
    })),
    getCookieHeader: vi.fn(async () => { events.push('dep:cookie'); return 'session=stub' }),
    getLiveFeedDecision: vi.fn(async () => (o.feed ?? { feed: 'uk', degraded: false, basis: 'probe_gb' }) as any),
    log: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
  }
}

async function run(o: Opts, call: (r: ReturnType<typeof createResolver>) => Promise<unknown>) {
  const resolver = createResolver(deps(o))
  const log = {
    info: (obj: Record<string, unknown>) => {
      if (obj.schema !== 'radiobox.span/v1') return
      const { stage, attrs, ok, dur_ms } = JSON.parse(JSON.stringify(obj))
      events.push([stage, attrs, ok])
      durs.push({ [stage]: dur_ms })
      expect(typeof dur_ms).toBe('number')
    },
  }
  return await new Promise<{ result?: unknown; error?: unknown }>((resolve) => {
    runWithTurnId('t', 'inherited', log, () => {
      call(resolver).then(result => resolve({ result }), error => resolve({ error }))
    })
  })
}

function errShape(e: unknown) {
  const r = e as ResolverError
  return { kind: r.kind, status: r.status, message: r.message, tried: r.tried, reason: r.reason }
}

/** Deep-equal AND byte-equal (key order included), as a serialising transport sees it. */
function expectEvents(expected: Event[]) {
  expect(events).toEqual(expected)
  expect(JSON.stringify(events)).toBe(JSON.stringify(expected))
}

/** dur_ms of the n-th span (0-based). */
const dur = (n: number) => Object.values(durs[n])[0]

const T1 = 'resolver.tier1', T2 = 'resolver.tier2', T3 = 'resolver.tier3'
const skip = (r: string) => ({ outcome: 'skip', skip_reason: r })

const rssOk = { tier: 'tier1', title: 'Ep', stream_url: 'https://rss/ep.mp3', programme_id: 'b006qykl', vpid: null, expires_at: null }
const t2Ok = { tier: 'tier2', title: 'T', stream_url: 'https://ms/t.mpd', vpid: 'p0vpid', expires_at: null }
const merged = (candidates: Candidate[], extra: Record<string, unknown> = {}) => ({
  candidates, rankPathPre: 'merged', tier1Count: 0, tier3Count: 0, programmesIndexCount: 0,
  tier3BrandsProbed: 0, tier3BrandsPromoted: 0, shortCircuitedTier3: false, chosenProgrammeId: null, ...extra,
})
const c1: Candidate = { programme_id: 'b006qykl', title: 'Desert Island Discs', href: '/sounds/brand/b006qykl', source: 'tier1' }
const c3play: Candidate = { programme_id: 'p0abc123', title: 'In Our Time', href: '/sounds/play/p0abc123', source: 'tier3' }
const c3brand: Candidate = { programme_id: 'b006qykl', title: 'In Our Time', href: '/sounds/brand/b006qykl', source: 'tier3' }

beforeEach(() => {
  vi.resetAllMocks()
  events = []
  durs = []
})

describe('tier span characterisation — live radio', () => {
  // spec: content-resolution/live-radio-resolve-emits-all-three-tier-spans
  it('tier2 hit (uk, probe basis): tier1 skip, tier2 win wrapping cookie+MediaSelector, tier3 skip', async () => {
    vi.mocked(t2Live).mockImplementation(work('t2Live', () => t2Ok) as any)
    const { result } = await run({}, r => r.resolveContent({ kind: 'live_radio', name: 'Radio 4' }))
    expect((result as any).live_feed_basis).toBe('probe_gb')
    expectEvents([
      [T1, skip('live_radio'), true],
      'dep:cookie', 'work:t2Live',
      [T2, { outcome: 'win', feed: 'uk', degraded: false, feed_basis: 'probe_gb' }, true],
      [T3, skip('live_radio_no_tier3'), true],
    ])
    expect(dur(1)).toBeGreaterThanOrEqual(WORK_MS - 5)
  })

  it('tier2 hit on the timeout rule skips the cookie', async () => {
    vi.mocked(t2Live).mockImplementation(work('t2Live', () => t2Ok) as any)
    await run({ feed: { feed: 'uk', degraded: false, basis: 'timeout_recent_gb' } },
      r => r.resolveContent({ kind: 'live_radio', name: 'Radio 4' }))
    expectEvents([
      [T1, skip('live_radio'), true],
      'work:t2Live',
      [T2, { outcome: 'win', feed: 'uk', degraded: false, feed_basis: 'timeout_recent_gb' }, true],
      [T3, skip('live_radio_no_tier3'), true],
    ])
  })

  it('forced ww, tier2 miss → tier_exhausted', async () => {
    vi.mocked(t2Live).mockImplementation(work('t2Live', fail(new Error('MediaSelector down'))) as any)
    const { error } = await run({}, r => r.resolveContent({ kind: 'live_radio', name: 'Radio 4', forceFeed: 'ww' }))
    expect(errShape(error)).toMatchObject({ kind: 'tier_exhausted', status: 422, tried: [{ tier: 'tier2', reason: 'MediaSelector down' }] })
    expectEvents([
      [T1, skip('live_radio'), true],
      'work:t2Live',
      [T2, { outcome: 'miss', feed: 'ww', degraded: true, feed_basis: 'uk_play_failed' }, false],
      [T3, skip('live_radio_no_tier3'), true],
    ])
    expect(dur(1)).toBeGreaterThanOrEqual(WORK_MS - 5)
  })

  it('unknown station emits no spans', async () => {
    const { error } = await run({}, r => r.resolveContent({ kind: 'live_radio', name: 'Radio 99' }))
    expect(errShape(error)).toMatchObject({ kind: 'unknown_entity', status: 404 })
    expectEvents([])
  })
})

describe('tier span characterisation — audio_candidate tier1 path', () => {
  // spec: latency-observability/tier-spans-emitted-with-outcome
  it('tier1 hit', async () => {
    vi.mocked(resolvePodcast).mockImplementation(work('rss', () => rssOk) as any)
    const { result } = await run({}, r => r.resolveContent({ kind: 'audio_candidate', candidate: c1 }))
    expect(result).toEqual(rssOk)
    expectEvents([
      'work:rss',
      [T1, { outcome: 'win' }, true],
      [T2, skip('tier1_path'), true],
      [T3, skip('tier1_path'), true],
    ])
    expect(dur(0)).toBeGreaterThanOrEqual(WORK_MS - 5)
  })

  it('tier1 miss with reason → tier_exhausted', async () => {
    vi.mocked(resolvePodcast).mockImplementation(work('rss', fail(
      new ResolverError('upstream_bad', 502, 'RSS body read failed', undefined, 'body_read_failed'))) as any)
    const { error } = await run({}, r => r.resolveContent({ kind: 'audio_candidate', candidate: c1 }))
    expect(errShape(error)).toMatchObject({ kind: 'tier_exhausted', status: 422, tried: [{ tier: 'tier1', reason: 'RSS body read failed' }] })
    expectEvents([
      'work:rss',
      [T1, { outcome: 'miss', miss_reason: 'body_read_failed' }, false],
      [T2, skip('tier1_path'), true],
      [T3, skip('tier1_path'), true],
    ])
  })

  // .scratch/search-improvements/11 unit 1: a catalog-listed programme whose
  // feed is empty or missing plays its latest episode via the Sounds brand.
  for (const [reason, err] of [
    ['empty_feed', new ResolverError('upstream_bad', 502, 'RSS feed for b006qykl had no items', undefined, 'empty_feed')],
    ['not_found', new ResolverError('unknown_entity', 404, 'No RSS feed found for programme b006qykl', undefined, 'not_found')],
  ] as const) {
    it(`tier1 ${reason} → tier3 brand fallback → tier2 hit`, async () => {
      vi.mocked(resolvePodcast).mockImplementation(work('rss', fail(err)) as any)
      vi.mocked(resolveBrandEpisodeVpid).mockImplementation(work('brand', () => ({ vpid: 'p0vpid', title: 'DID', episodePid: 'm0ep' })) as any)
      vi.mocked(t2OnDemand).mockImplementation(work('t2OnDemand', () => t2Ok) as any)
      const { result } = await run({}, r => r.resolveContent({ kind: 'audio_candidate', candidate: c1 }))
      expect(vi.mocked(resolveBrandEpisodeVpid)).toHaveBeenCalledWith('b006qykl')
      expect(result).toEqual({ ...t2Ok, programme_id: 'b006qykl', episode_pid: 'm0ep' })
      expectEvents([
        'work:rss',
        [T1, { outcome: 'miss', miss_reason: reason }, false],
        'work:brand',
        [T3, { outcome: 'win', vpid_source: 'programmes_json' }, true],
        'work:t2OnDemand',
        [T2, { outcome: 'win' }, true],
      ])
    })
  }

  // A pid-specific play (cold resume, episode selector) must never land on the
  // brand's latest episode: an empty/missing feed keeps its pre-fallback error.
  for (const [reason, err, kind, status] of [
    ['empty_feed', new ResolverError('upstream_bad', 502, 'RSS feed for b006qykl had no items', undefined, 'empty_feed'), 'tier_exhausted', 422],
    ['not_found', new ResolverError('unknown_entity', 404, 'No RSS feed found for programme b006qykl', undefined, 'not_found'), 'unknown_entity', 404],
  ] as const) {
    it(`tier1 ${reason} with episodePid → no brand fallback, ${kind}`, async () => {
      vi.mocked(resolvePodcast).mockImplementation(work('rss', fail(err)) as any)
      const { error } = await run({}, r => r.resolveContent({ kind: 'audio_candidate', candidate: c1, episodePid: 'm0zzzzzz' }))
      expect(errShape(error)).toMatchObject({ kind, status })
      expect(vi.mocked(resolveBrandEpisodeVpid)).not.toHaveBeenCalled()
      expectEvents([
        'work:rss',
        [T1, { outcome: 'miss', miss_reason: reason }, false],
        [T2, skip('tier1_path'), true],
        [T3, skip('tier1_path'), true],
      ])
    })
  }

  // spec: content-resolution-service/all-tiers-exhausted
  it('tier1 empty_feed + brand lookup miss → tier_exhausted listing tier1 and tier3, no browser', async () => {
    vi.mocked(resolvePodcast).mockImplementation(work('rss', fail(
      new ResolverError('upstream_bad', 502, 'RSS feed for b006qykl had no items', undefined, 'empty_feed'))) as any)
    vi.mocked(resolveBrandEpisodeVpid).mockImplementation(work('brand', () => null) as any)
    const { error } = await run({}, r => r.resolveContent({ kind: 'audio_candidate', candidate: c1 }))
    expect(errShape(error)).toMatchObject({ kind: 'tier_exhausted', status: 422, tried: [
      { tier: 'tier1', reason: 'RSS feed for b006qykl had no items' },
      { tier: 'tier3', reason: expect.any(String) },
    ] })
    expect(vi.mocked(vpidExtract)).not.toHaveBeenCalled()
    expectEvents([
      'work:rss',
      [T1, { outcome: 'miss', miss_reason: 'empty_feed' }, false],
      'work:brand',
      [T3, { outcome: 'miss', brand_json: 'miss' }, false],
      [T2, skip('tier3_browser_failed'), true],
    ])
  })

  it('tier1 miss, plain error → miss_reason unknown', async () => {
    vi.mocked(resolvePodcast).mockImplementation(work('rss', fail(new Error('feed 404'))) as any)
    await run({}, r => r.resolveContent({ kind: 'audio_candidate', candidate: c1 }))
    expectEvents([
      'work:rss',
      [T1, { outcome: 'miss', miss_reason: 'unknown' }, false],
      [T2, skip('tier1_path'), true],
      [T3, skip('tier1_path'), true],
    ])
  })

  // spec: content-resolution/content-not-found-does-not-trigger-fallback
  it('tier1 definitive miss (unknown episode) → 404 unchanged', async () => {
    vi.mocked(resolvePodcast).mockImplementation(work('rss', fail(
      new ResolverError('unknown_entity', 404, 'no episode', undefined, 'unknown_episode'))) as any)
    const { error } = await run({}, r => r.resolveContent({ kind: 'audio_candidate', candidate: c1, episodePid: 'm0zzzzzz' }))
    expect(errShape(error)).toMatchObject({ kind: 'unknown_entity', status: 404, reason: 'unknown_episode' })
    expectEvents([
      'work:rss',
      [T1, { outcome: 'miss', miss_reason: 'unknown_episode' }, false],
      [T2, skip('tier1_path'), true],
      [T3, skip('tier1_path'), true],
    ])
  })
})

describe('tier span characterisation — audio_candidate tier3 path', () => {
  it('tier3 browser hit → tier2 hit', async () => {
    vi.mocked(vpidExtract).mockImplementation(work('vpid', () => ({ vpid: 'p0vpid', title: 'IOT', id: 'p0abc123' })) as any)
    vi.mocked(t2OnDemand).mockImplementation(work('t2OnDemand', () => t2Ok) as any)
    const { result } = await run({}, r => r.resolveContent({ kind: 'audio_candidate', candidate: c3play }))
    expect(result).toEqual({ ...t2Ok, programme_id: 'p0abc123', episode_pid: null })
    expectEvents([
      [T1, skip('tier3_candidate'), true],
      'dep:getPage', 'work:vpid',
      [T3, { outcome: 'win', vpid_source: 'browser' }, true],
      'work:t2OnDemand',
      [T2, { outcome: 'win' }, true],
    ])
    expect(dur(1)).toBeGreaterThanOrEqual(WORK_MS - 5)
    expect(dur(2)).toBeGreaterThanOrEqual(WORK_MS - 5)
  })

  it('tier3 brand-json hit → tier2 hit', async () => {
    vi.mocked(resolveBrandEpisodeVpid).mockImplementation(work('brand', () => ({ vpid: 'p0vpid', title: 'IOT', episodePid: 'm0ep' })) as any)
    vi.mocked(t2OnDemand).mockImplementation(work('t2OnDemand', () => t2Ok) as any)
    const { result } = await run({}, r => r.resolveContent({ kind: 'audio_candidate', candidate: c3brand, episodePid: 'm0ignored' }))
    expect(result).toEqual({ ...t2Ok, programme_id: 'b006qykl', episode_pid: 'm0ep' })
    expectEvents([
      [T1, skip('tier3_candidate'), true],
      'work:brand',
      [T3, { outcome: 'win', vpid_source: 'programmes_json' }, true],
      'work:t2OnDemand',
      [T2, { outcome: 'win' }, true],
    ])
  })

  // spec: content-resolution/tier-3-candidate-failure-emits-a-tier-exhausted-traceable-span-sequence
  it('tier3 brand-json miss → browser hit → tier2 miss', async () => {
    vi.mocked(resolveBrandEpisodeVpid).mockImplementation(work('brand', () => null) as any)
    vi.mocked(vpidExtract).mockImplementation(work('vpid', () => ({ vpid: 'p0vpid', title: 'IOT', id: 'b006qykl' })) as any)
    vi.mocked(t2OnDemand).mockImplementation(work('t2OnDemand', fail(new Error('selectionunavailable'))) as any)
    const { error } = await run({}, r => r.resolveContent({ kind: 'audio_candidate', candidate: c3brand }))
    expect(errShape(error)).toMatchObject({ kind: 'tier_exhausted', status: 422, message: "Candidate resolution failed for 'In Our Time'", tried: [{ tier: 'tier2', reason: 'selectionunavailable' }] })
    expectEvents([
      [T1, skip('tier3_candidate'), true],
      'work:brand', 'dep:getPage', 'work:vpid',
      [T3, { outcome: 'win', brand_json: 'miss', vpid_source: 'browser' }, true],
      'work:t2OnDemand',
      [T2, { outcome: 'miss' }, false],
    ])
    expect(dur(1)).toBeGreaterThanOrEqual(2 * WORK_MS - 5)
  })

  it('tier3 miss (vpid extraction fails) → tier2 skip tier3_browser_failed', async () => {
    vi.mocked(vpidExtract).mockImplementation(work('vpid', fail(new Error('VPID not found'))) as any)
    const { error } = await run({}, r => r.resolveContent({ kind: 'audio_candidate', candidate: c3play }))
    expect(errShape(error)).toMatchObject({ kind: 'tier_exhausted', status: 422, tried: [{ tier: 'tier3', reason: 'VPID not found' }] })
    expectEvents([
      [T1, skip('tier3_candidate'), true],
      'dep:getPage', 'work:vpid',
      [T3, { outcome: 'miss' }, false],
      [T2, skip('tier3_browser_failed'), true],
    ])
  })

  it('browser down inside tier3 → tier2 skip browser_unavailable, 503 rethrown', async () => {
    vi.mocked(resolveBrandEpisodeVpid).mockImplementation(work('brand', () => null) as any)
    const { error } = await run({ browserState: 'crashed' }, r => r.resolveContent({ kind: 'audio_candidate', candidate: c3brand }))
    expect(errShape(error)).toMatchObject({ kind: 'browser_unavailable', status: 503, message: 'Browser unavailable (state=crashed)', tried: undefined })
    expectEvents([
      [T1, skip('tier3_candidate'), true],
      'work:brand',
      [T3, { outcome: 'miss', brand_json: 'miss' }, false],
      [T2, skip('browser_unavailable'), true],
    ])
  })

  it('VPN down on the tier3 path: only the tier1 skip span, then vpn_unavailable', async () => {
    const { error } = await run({ vpnConnected: false }, r => r.resolveContent({ kind: 'audio_candidate', candidate: c3play }))
    expect(errShape(error)).toMatchObject({ kind: 'vpn_unavailable' })
    expectEvents([[T1, skip('tier3_candidate'), true]])
  })
})

describe('tier span characterisation — audio_search', () => {
  it('search → tier1 candidate hit', async () => {
    vi.mocked(mergedAudioSearch).mockImplementation(work('search', () => merged([c1], { tier1Count: 1 })) as any)
    vi.mocked(resolvePodcast).mockImplementation(work('rss', () => rssOk) as any)
    await run({}, r => r.resolveContent({ kind: 'audio_search', name: 'Desert Island Discs' }))
    expectEvents([
      'dep:getPage', 'work:search', 'work:rss',
      [T1, { outcome: 'win' }, true],
      [T2, skip('tier1_path'), true],
      [T3, skip('tier1_path'), true],
    ])
  })

  it('search → tier3 candidate hit', async () => {
    vi.mocked(mergedAudioSearch).mockImplementation(work('search', () => merged([{ ...c3play, score: 1 }])) as any)
    vi.mocked(vpidExtract).mockImplementation(work('vpid', () => ({ vpid: 'p0vpid', title: 'IOT', id: 'p0abc123' })) as any)
    vi.mocked(t2OnDemand).mockImplementation(work('t2OnDemand', () => t2Ok) as any)
    await run({}, r => r.resolveContent({ kind: 'audio_search', name: 'In Our Time' }))
    expectEvents([
      'dep:getPage', 'work:search',
      [T1, skip('tier3_candidate'), true],
      'dep:getPage', 'work:vpid',
      [T3, { outcome: 'win', vpid_source: 'browser' }, true],
      'work:t2OnDemand',
      [T2, { outcome: 'win' }, true],
    ])
  })

  it('no candidates → relevance-floor triad, 404', async () => {
    vi.mocked(mergedAudioSearch).mockImplementation(work('search', () => merged([])) as any)
    const { error } = await run({}, r => r.resolveContent({ kind: 'audio_search', name: 'zzz' }))
    expect(errShape(error)).toMatchObject({ kind: 'unknown_entity', status: 404, message: 'No matching programme found for query: zzz' })
    expectEvents([
      'dep:getPage', 'work:search',
      [T1, { outcome: 'miss', miss_reason: 'no_candidates' }, true],
      [T2, skip('no_candidates'), true],
      [T3, skip('no_candidates'), true],
    ])
  })

  it('irrelevant candidate → relevance-floor triad, 404', async () => {
    vi.mocked(mergedAudioSearch).mockImplementation(work('search', () => merged([{ ...c1, score: 0 }])) as any)
    const { error } = await run({}, r => r.resolveContent({ kind: 'audio_search', name: 'zzz' }))
    expect(errShape(error)).toMatchObject({ kind: 'unknown_entity', status: 404 })
    expectEvents([
      'dep:getPage', 'work:search',
      [T1, { outcome: 'miss', miss_reason: 'no_relevant_candidate' }, true],
      [T2, skip('no_relevant_candidate'), true],
      [T3, skip('no_relevant_candidate'), true],
    ])
  })

  it('VPN gate skip', async () => {
    const { error } = await run({ vpnConnected: false }, r => r.resolveContent({ kind: 'audio_search', name: 'x' }))
    expect(errShape(error)).toMatchObject({ kind: 'vpn_unavailable' })
    expectEvents([
      [T1, skip('vpn_unavailable'), true],
      [T2, skip('vpn_unavailable'), true],
      [T3, skip('vpn_unavailable'), true],
    ])
  })

  it('browser gate skip', async () => {
    const { error } = await run({ browserState: 'launching' }, r => r.resolveContent({ kind: 'audio_search', name: 'x' }))
    expect(errShape(error)).toMatchObject({ kind: 'browser_unavailable', status: 503, message: 'Browser unavailable (state=launching)' })
    expectEvents([
      [T1, skip('browser_unavailable'), true],
      [T2, skip('browser_unavailable'), true],
      [T3, skip('browser_unavailable'), true],
    ])
  })
})

describe('tier span characterisation — searchAudio (search_only)', () => {
  it('tier1 win, tier3 win', async () => {
    vi.mocked(mergedAudioSearch).mockImplementation(work('search', () => merged([c1], { tier1Count: 1, tier3Count: 2 })) as any)
    await run({}, r => r.searchAudio('Desert'))
    expectEvents([
      'dep:getPage', 'work:search',
      [T1, { outcome: 'win' }, true],
      [T2, skip('search_only'), true],
      [T3, { outcome: 'win' }, true],
    ])
    expect(dur(0)).toBeGreaterThanOrEqual(WORK_MS - 5)
  })

  it('catalog short-circuit', async () => {
    vi.mocked(mergedAudioSearch).mockImplementation(work('search', () => merged([c1], { tier1Count: 1, shortCircuitedTier3: true })) as any)
    await run({}, r => r.searchAudio('Desert'))
    expectEvents([
      'dep:getPage', 'work:search',
      [T1, { outcome: 'win' }, true],
      [T2, skip('search_only'), true],
      [T3, skip('catalog_short_circuit'), true],
    ])
  })

  it('both miss', async () => {
    vi.mocked(mergedAudioSearch).mockImplementation(work('search', () => merged([])) as any)
    await run({}, r => r.searchAudio('zzz'))
    expectEvents([
      'dep:getPage', 'work:search',
      [T1, { outcome: 'miss' }, true],
      [T2, skip('search_only'), true],
      [T3, { outcome: 'miss' }, true],
    ])
  })

  it('search throws: tier1 miss ok=false, nothing else', async () => {
    vi.mocked(mergedAudioSearch).mockImplementation(work('search', fail(new Error('boom'))) as any)
    const { error } = await run({}, r => r.searchAudio('zzz'))
    expect((error as Error).message).toBe('boom')
    expectEvents(['dep:getPage', 'work:search', [T1, { outcome: 'miss' }, false]])
  })
})
