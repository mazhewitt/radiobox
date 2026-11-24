/**
 * podcasts: "play in our time" through the REAL `/play` handler, the REAL
 * resolver cascade, the REAL merged search and the REAL Tier 1 RSS resolver
 * (`resolvePodcast`). The curated catalog holds In Our Time (`b006qykl`), so
 * Tier 1 produces one deterministic-clear candidate and the merged search
 * short-circuits Tier 3. The RSS feed is served by a stubbed `fetch`; the
 * newest item is the one played.
 *
 * The Tier 3 browser search (`searchCandidates`) is the only stubbed leg of the
 * search. Two shapes: held pending for the whole request (so a response that
 * waited on it could never arrive), and rejecting (so a failure that leaked
 * into the response would show). Neither may contribute anything.
 *
 * The orchestrator half of the scenario (the turn routes to `play_audio` and
 * the resolver's on-demand path, and heard-aware selection plays the newest
 * episode because it is unheard) is proven by
 * `crates/radiobox-orchestrator/tests/podcasts_play_latest_unheard_in_our_time_episode.rs`.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import Fastify from 'fastify'

let tick = 0

vi.mock('../../src/playback.js', () => ({
  startPlayback: vi.fn(async () => {}),
  pausePlayback: vi.fn(),
  unpausePlayback: vi.fn(),
  stopPlayback: vi.fn(),
  // The first-playing gate needs an advancing media time.
  getState: vi.fn(() => ({ state: 'playing', title: 'In Our Time — Newest', source: 'tier1', startedAt: '2026-11-24T08:00:00.000Z', mediaTime: (tick += 1) })),
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
  duckPlayback: vi.fn(),
  restorePlayback: vi.fn(),
  seekPlayback: vi.fn(),
}))
vi.mock('../../src/catalog.js', () => ({ resolveStationId: vi.fn(() => null) }))
vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-11-24T00:00:00Z' })),
}))
vi.mock('../../src/schedules.js', () => ({ fetchSchedule: vi.fn() }))
vi.mock('../../src/zone.js', () => ({ prepareZoneForPlayback: vi.fn(async () => {}) }))
vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(),
  resolveOnDemand: vi.fn(),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))
vi.mock('../../src/tiers/tier2MediaSelector.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/tiers/tier2MediaSelector.js')>()),
  resolveLiveRadio: vi.fn(),
  resolveOnDemand: vi.fn(),
}))
vi.mock('../../src/resolver/brandEpisode.js', () => ({ resolveBrandEpisodeVpid: vi.fn() }))

import { searchCandidates, resolveOnDemand as vpidExtract, type Candidate } from '../../src/resolver/vpidExtraction.js'
import { resolveOnDemand as t2OnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveBrandEpisodeVpid } from '../../src/resolver/brandEpisode.js'
import { resetFeedCacheForTests } from '../../src/tiers/tier1Rss.js'
import { startPlayback } from '../../src/playback.js'
import { setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { phoneticEncode } from '../../src/catalog/directory.js'
import { createResolver } from '../../src/resolver/index.js'
import { registerPlayRoute } from '../../src/playRoute.js'

const IN_OUR_TIME_PID = 'b006qykl'
const IN_OUR_TIME_TITLE = 'In Our Time'
const FEED_URL = `https://podcasts.files.bbci.co.uk/${IN_OUR_TIME_PID}.rss`
const NEWEST_ENCLOSURE = 'https://open.live.bbc.co.uk/mediaselector/6/redir/version/2.0/mediaset/audio-nondrm-download/proto/https/vpid/p0newest.mp3'
const OLDER_ENCLOSURE = 'https://open.live.bbc.co.uk/mediaselector/6/redir/version/2.0/mediaset/audio-nondrm-download/proto/https/vpid/p0older0.mp3'

// Newest first, as BBC feeds are.
const FEED_XML = `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
  <channel>
    <title>In Our Time</title>
    <item>
      <title>Newest</title>
      <guid>urn:bbc:podcast:m002new1</guid>
      <pubDate>Thu, 20 Nov 2026 09:00:00 GMT</pubDate>
      <enclosure url="${NEWEST_ENCLOSURE}" type="audio/mpeg" length="1"/>
    </item>
    <item>
      <title>Older</title>
      <guid>urn:bbc:podcast:m002old1</guid>
      <pubDate>Thu, 13 Nov 2026 09:00:00 GMT</pubDate>
      <enclosure url="${OLDER_ENCLOSURE}" type="audio/mpeg" length="1"/>
    </item>
  </channel>
</rss>`

type Tier3Shape = 'pending' | 'rejecting'

/** Released in afterEach so a pending Tier 3 search does not leak. */
let releaseTier3: (cands: Candidate[]) => void = () => {}
let tier3Settled = false
let fetchedUrls: string[] = []

function deps(infoLines: { obj: Record<string, unknown>; msg: string }[], warn: ReturnType<typeof vi.fn>) {
  return {
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-11-24T00:00:00Z' })),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }) as any),
    log: {
      info: (obj: object, msg: string) => { infoLines.push({ obj: obj as Record<string, unknown>, msg }) },
      warn,
      error: vi.fn(),
    },
  }
}

function stubTier3(shape: Tier3Shape): void {
  if (shape === 'pending') {
    vi.mocked(searchCandidates).mockImplementation(() => new Promise<Candidate[]>((resolve) => {
      releaseTier3 = (cands) => { tier3Settled = true; resolve(cands) }
    }))
  } else {
    vi.mocked(searchCandidates).mockImplementation(async () => {
      tier3Settled = true
      throw new Error('tier3 browser search exploded')
    })
  }
}

beforeEach(() => {
  vi.clearAllMocks()
  tick = 0
  tier3Settled = false
  fetchedUrls = []
  releaseTier3 = () => {}
  resetFeedCacheForTests()
  setCatalogCache(new Map([[IN_OUR_TIME_PID, {
    programme_id: IN_OUR_TIME_PID,
    title: IN_OUR_TIME_TITLE,
    feed_url: FEED_URL,
    network_id: 'radio4',
    last_publish_date: '',
    title_phonetic: phoneticEncode(IN_OUR_TIME_TITLE),
  }]]))
  setProgrammesIndex(new Map())
  vi.spyOn(global, 'fetch').mockImplementation(async (input: any) => {
    const url = String(input instanceof Request ? input.url : input)
    fetchedUrls.push(url)
    if (url === FEED_URL) return new Response(FEED_XML, { status: 200, headers: { 'content-type': 'application/rss+xml' } })
    return new Response('', { status: 404 })
  })
  vi.mocked(vpidExtract).mockRejectedValue(new Error('tier3 VPID extraction must not run'))
  vi.mocked(resolveBrandEpisodeVpid).mockRejectedValue(new Error('tier3 brand lookup must not run'))
  vi.mocked(t2OnDemand).mockRejectedValue(new Error('tier2 MediaSelector must not run'))
})

afterEach(() => {
  releaseTier3([{ programme_id: 'p0zzzzzz', title: 'In Our Time (browser)', href: '/sounds/play/p0zzzzzz' } as Candidate])
  vi.restoreAllMocks()
  resetFeedCacheForTests()
  setCatalogCache(new Map())
  setProgrammesIndex(new Map())
})

describe('podcasts — play latest In Our Time via the Tier 1 RSS short-circuit', () => {
  for (const shape of ['pending', 'rejecting'] as Tier3Shape[]) {
    // spec: podcasts/play-latest-episode-of-a-curated-podcast-via-tier-1-rss-short-circuit
    it(`plays the newest b006qykl RSS enclosure without waiting on Tier 3 (tier3 ${shape})`, async () => {
      stubTier3(shape)
      const infoLines: { obj: Record<string, unknown>; msg: string }[] = []
      const warn = vi.fn()
      const app = Fastify()
      registerPlayRoute(app, { resolver: createResolver(deps(infoLines, warn) as any) })
      await app.ready()

      const res = await app.inject({ method: 'POST', url: '/play', payload: { kind: 'audio', name: 'in our time' } })

      // The resolver's merged on-demand path ran, and the curated catalog gave
      // one deterministic-clear Tier 1 candidate for b006qykl: short-circuit.
      expect(searchCandidates).toHaveBeenCalledTimes(1)
      const merged = infoLines.filter(l => l.msg === 'merged audio search').map(l => l.obj)
      expect(merged).toHaveLength(1)
      expect(merged[0]).toMatchObject({
        rank_path_pre: 'catalog_short_circuit',
        short_circuited_tier3: true,
        tier1_count: 1,
        tier3_count: 0,
        merged_count: 1,
        chosen_programme_id: IN_OUR_TIME_PID,
      })

      // Plays the most recent enclosure from the curated feed URL.
      expect(fetchedUrls).toContain(FEED_URL)
      expect(startPlayback).toHaveBeenCalledTimes(1)
      expect(vi.mocked(startPlayback).mock.calls[0][0]).toMatchObject({ url: NEWEST_ENCLOSURE, tier: 'tier1', source: 'tier1' })
      expect(res.statusCode).toBe(200)
      const body = res.json()
      expect(body.source).toBe('tier1')
      expect(body.programme_id).toBe(IN_OUR_TIME_PID)

      // The response did not wait on Tier 3: a pending search is still
      // pending now that the request has been answered.
      if (shape === 'pending') expect(tier3Settled).toBe(false)
      // Its failure (if any) is discarded: not logged, not in the response.
      expect(warn).not.toHaveBeenCalled()
      expect(body).not.toHaveProperty('tried')
      expect(JSON.stringify(body)).not.toContain('tier3')
      expect(JSON.stringify(body)).not.toContain('exploded')
      // …and Tier 3 contributes nothing: no Tier 3 / Tier 2 resolution leg ran.
      expect(vpidExtract).not.toHaveBeenCalled()
      expect(resolveBrandEpisodeVpid).not.toHaveBeenCalled()
      expect(t2OnDemand).not.toHaveBeenCalled()
      await app.close()
    })
  }
})
