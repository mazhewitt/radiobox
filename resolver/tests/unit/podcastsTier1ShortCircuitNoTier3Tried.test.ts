/**
 * podcasts: a known curated brand resolved via the Tier 1 catalog
 * short-circuit answers `POST /play` with `source: "tier1"`, carries no
 * `tried` entries for tier3, and the Tier 3 browser search contributes
 * nothing because it is never awaited.
 *
 * The REAL `/play` handler → `createResolver` → cascade → `searchAudio` →
 * `mergedAudioSearch` chain runs here. Stubbed only below it: the Tier 3
 * browser search (`searchCandidates`, held pending for the whole request so
 * an await on it could never return), the Tier 1 RSS fetch (`resolvePodcast`),
 * the Tier 3 / Tier 2 resolution legs (so a call to them is visible), and the
 * mpv/zone playback side.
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
  getState: vi.fn(() => ({ state: 'playing', title: 'Desert Island Discs — Ep', source: 'tier1', startedAt: '2026-11-23T08:00:00.000Z', mediaTime: (tick += 1) })),
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
  duckPlayback: vi.fn(),
  restorePlayback: vi.fn(),
  seekPlayback: vi.fn(),
}))
vi.mock('../../src/catalog.js', () => ({ resolveStationId: vi.fn(() => null) }))
vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-11-23T00:00:00Z' })),
}))
vi.mock('../../src/schedules.js', () => ({ fetchSchedule: vi.fn() }))
vi.mock('../../src/zone.js', () => ({ prepareZoneForPlayback: vi.fn(async () => {}) }))
vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(),
  resolveOnDemand: vi.fn(),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))
vi.mock('../../src/tiers/tier1Rss.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/tiers/tier1Rss.js')>()),
  resolvePodcast: vi.fn(),
}))
vi.mock('../../src/tiers/tier2MediaSelector.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/tiers/tier2MediaSelector.js')>()),
  resolveLiveRadio: vi.fn(),
  resolveOnDemand: vi.fn(),
}))
vi.mock('../../src/resolver/brandEpisode.js', () => ({ resolveBrandEpisodeVpid: vi.fn() }))

import { searchCandidates, resolveOnDemand as vpidExtract, type Candidate } from '../../src/resolver/vpidExtraction.js'
import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { resolveOnDemand as t2OnDemand } from '../../src/tiers/tier2MediaSelector.js'
import { resolveBrandEpisodeVpid } from '../../src/resolver/brandEpisode.js'
import { setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { phoneticEncode } from '../../src/catalog/directory.js'
import { createResolver } from '../../src/resolver/index.js'
import { registerPlayRoute } from '../../src/playRoute.js'

const CURATED_PID = 'b006qnmr'
const CURATED_TITLE = 'Desert Island Discs'

/** Released in afterEach so the pending Tier 3 search does not leak. */
let releaseTier3: (cands: Candidate[]) => void = () => {}
let tier3Settled = false

function deps(infoLines: { obj: Record<string, unknown>; msg: string }[]) {
  return {
    getPage: vi.fn(async () => ({}) as any),
    getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
    resolveStationId: vi.fn(() => null),
    getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-11-23T00:00:00Z' })),
    getCookieHeader: vi.fn(async () => 'session=stub'),
    getLiveFeedDecision: vi.fn(async () => ({ feed: 'uk', degraded: false, basis: 'probe_gb' }) as any),
    log: {
      info: (obj: object, msg: string) => { infoLines.push({ obj: obj as Record<string, unknown>, msg }) },
      warn: vi.fn(),
      error: vi.fn(),
    },
  }
}

beforeEach(() => {
  vi.clearAllMocks()
  tick = 0
  tier3Settled = false
  setCatalogCache(new Map([[CURATED_PID, {
    programme_id: CURATED_PID,
    title: CURATED_TITLE,
    feed_url: `https://podcasts.files.bbci.co.uk/${CURATED_PID}.rss`,
    network_id: 'radio4',
    last_publish_date: '',
    title_phonetic: phoneticEncode(CURATED_TITLE),
  }]]))
  setProgrammesIndex(new Map())
  // The Tier 3 browser search stays pending until afterEach releases it, so
  // any code path that awaits it cannot answer the request.
  vi.mocked(searchCandidates).mockImplementation(() => new Promise<Candidate[]>((resolve) => {
    releaseTier3 = (cands) => { tier3Settled = true; resolve(cands) }
  }))
  vi.mocked(resolvePodcast).mockResolvedValue({
    tier: 'tier1', title: `${CURATED_TITLE} — Ep`, stream_url: 'https://podcasts.example.invalid/ep.mp3',
    programme_id: CURATED_PID, vpid: null, expires_at: null,
  } as any)
  vi.mocked(vpidExtract).mockRejectedValue(new Error('tier3 VPID extraction must not run'))
  vi.mocked(resolveBrandEpisodeVpid).mockRejectedValue(new Error('tier3 brand lookup must not run'))
  vi.mocked(t2OnDemand).mockRejectedValue(new Error('tier2 MediaSelector must not run'))
})

afterEach(() => {
  releaseTier3([])
  setCatalogCache(new Map())
  setProgrammesIndex(new Map())
})

describe('podcasts — tier 1 short-circuit', () => {
  // spec: podcasts/tier-1-short-circuit-does-not-record-tier-3-attempts
  it('a curated brand resolved via the tier1 short-circuit plays as source tier1 with no tier3 tried entries and no tier3 contribution', async () => {
    const infoLines: { obj: Record<string, unknown>; msg: string }[] = []
    const app = Fastify()
    registerPlayRoute(app, { resolver: createResolver(deps(infoLines) as any) })
    await app.ready()

    const res = await app.inject({ method: 'POST', url: '/play', payload: { kind: 'audio', name: 'desert island discs' } })

    // WHEN: resolved via the Tier 1 catalog short-circuit. The Tier 3 browser
    // search was started but the request completed while it was still pending,
    // so nothing from it was awaited or merged.
    expect(searchCandidates).toHaveBeenCalledTimes(1)
    expect(tier3Settled).toBe(false)
    const merged = infoLines.filter(l => l.msg === 'merged audio search').map(l => l.obj)
    expect(merged).toHaveLength(1)
    expect(merged[0]).toMatchObject({
      rank_path_pre: 'catalog_short_circuit',
      short_circuited_tier3: true,
      tier1_count: 1,
      tier3_count: 0,
      chosen_programme_id: CURATED_PID,
    })
    expect(resolvePodcast).toHaveBeenCalledWith(CURATED_PID, CURATED_TITLE, undefined)

    // THEN: no tried entries for tier3, and no tier3 resolution attempt.
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body).not.toHaveProperty('tried')
    expect(JSON.stringify(body)).not.toContain('tier3')
    expect(vpidExtract).not.toHaveBeenCalled()
    expect(resolveBrandEpisodeVpid).not.toHaveBeenCalled()
    expect(t2OnDemand).not.toHaveBeenCalled()

    // AND: the response indicates source tier1.
    expect(body.source).toBe('tier1')
    expect(body.state).toBe('playing')
    expect(body.programme_id).toBe(CURATED_PID)
    await app.close()
  })
})
