/**
 * Contract fixtures for every orchestrator-facing resolver response.
 *
 * The real Fastify handlers run here (via `app.inject`) against the same fakes
 * the route unit tests use — the fixture More or Less feed, a real
 * `EpisodeMemory` in a tempdir with a pinned clock, and a stubbed mpv/playback
 * module — and each body is written to `contracts/resolver/<route>/<case>.json`
 * at the repository root. Those files are the ONLY source of resolver response
 * shapes in orchestrator tests (see `resolve::contracts`).
 *
 * Two rules:
 *   - The snapshot value is `JSON.stringify(body, null, 2) + '\n'`, a STRING.
 *     `toMatchFileSnapshot` pretty-prints an object as `Object {…}`, which
 *     serde cannot read.
 *   - Every field must be deterministic. Timestamps are pinned through the
 *     fakes; nothing here may depend on wall clock, tempdir names or ports.
 *
 * Regenerate deliberately: `cd resolver && npx vitest run tests/contract -u`.
 */
import Fastify from 'fastify'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve as resolvePath } from 'node:path'
import { fileURLToPath } from 'node:url'

// ── Playback module fake: deterministic state, no mpv ─────────────────────────

interface FakeState {
  state: string
  title?: string
  source?: string
  startedAt?: string
  mediaTime?: number
  duration?: number | null
  stationId?: string
  programmeId?: string
  episodePid?: string
}

/** Pinned everywhere a playback timestamp reaches the wire. */
const STARTED_AT = '2026-09-11T18:04:05.000Z'
/** Pinned clock for `EpisodeMemory.last_played_at`. */
const LAST_PLAYED_AT = '2026-09-11T17:00:00.000Z'

let fakeState: FakeState = { state: 'idle' }
/** The first-playing gate needs an advancing `mediaTime`; only the play routes
 *  want it, and `mediaTime` is not on a play response body. */
let advanceMediaTime = false
let tick = 0

function setState(next: FakeState): void {
  fakeState = next
}

vi.mock('../../src/playback.js', () => ({
  startPlayback: vi.fn(async () => {}),
  pausePlayback: vi.fn(async () => ({ ...fakeState })),
  unpausePlayback: vi.fn(async () => ({ ...fakeState })),
  stopPlayback: vi.fn(async () => ({ ...fakeState })),
  getState: vi.fn(() => (advanceMediaTime ? { ...fakeState, mediaTime: (tick += 1) } : { ...fakeState })),
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
  duckPlayback: vi.fn(),
  restorePlayback: vi.fn(),
  seekPlayback: vi.fn(),
}))

vi.mock('../../src/catalog.js', () => ({
  resolveStationId: vi.fn((name: string) => (name === 'Radio 4' ? 'bbc_radio_fourfm' : null)),
}))

vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-09-11T00:00:00Z' })),
}))

vi.mock('../../src/schedules.js', () => ({
  fetchSchedule: vi.fn(),
}))

vi.mock('../../src/zone.js', () => ({
  prepareZoneForPlayback: vi.fn(async () => {}),
}))

// ── Imports after the mocks ──────────────────────────────────────────────────

import { seekPlayback } from '../../src/playback.js'
import { registerPlayRoute } from '../../src/playRoute.js'
import { registerProgrammesRoute } from '../../src/programmesRoute.js'
import { registerResolveRoute } from '../../src/resolveRoute.js'
import { registerCatalogMatchRoute } from '../../src/catalogMatchRoute.js'
import { setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { phoneticEncode } from '../../src/catalog/directory.js'
import { EpisodeMemory } from '../../src/episodeMemory.js'
import { resetFeedCacheForTests } from '../../src/tiers/tier1Rss.js'
import { ResolverError, type Resolved } from '../../src/types.js'
import type { Resolver, ContentQuery } from '../../src/resolver/index.js'
import { fixtureItems, fixtureRss } from '../unit/fixtures/moreOrLessFeed.js'

// ── Contract file plumbing ───────────────────────────────────────────────────

/** Repo root `contracts/resolver`, independent of cwd. */
const CONTRACTS_DIR = resolvePath(fileURLToPath(import.meta.url), '../../../../contracts/resolver')

async function snapshot(name: string, body: unknown): Promise<void> {
  await expect(JSON.stringify(body, null, 2) + '\n').toMatchFileSnapshot(join(CONTRACTS_DIR, `${name}.json`))
}

// ── App builders ─────────────────────────────────────────────────────────────

function makeResolver(opts: {
  resolveContent?: (q: ContentQuery) => Promise<Resolved>
  searchAudio?: (name: string) => Promise<any>
} = {}): Resolver {
  return {
    resolveContent: vi.fn(opts.resolveContent ?? (async () => { throw new Error('resolveContent not stubbed') })),
    searchAudio: vi.fn(opts.searchAudio ?? (async () => { throw new Error('searchAudio not stubbed') })),
  }
}

async function playApp(resolver: Resolver) {
  const app = Fastify()
  registerPlayRoute(app, { resolver })
  await app.ready()
  return app
}

async function resolveApp(resolver: Resolver) {
  const app = Fastify()
  registerResolveRoute(app, { resolver })
  await app.ready()
  return app
}

const PROGRAMME = 'b006qshd'

function newMemory(): EpisodeMemory {
  const dir = mkdtempSync(join(tmpdir(), 'contract-episode-memory-'))
  return new EpisodeMemory(join(dir, 'episode-memory.json'), undefined, () => new Date(LAST_PLAYED_AT))
}

async function programmesApp(memory: EpisodeMemory) {
  const app = Fastify()
  registerProgrammesRoute(app, { memory, catalog: { has: (pid: string) => pid === PROGRAMME } })
  await app.ready()
  return app
}

let fetchStub: ReturnType<typeof vi.spyOn>

beforeEach(() => {
  vi.clearAllMocks()
  fakeState = { state: 'idle' }
  advanceMediaTime = false
  tick = 0
  resetFeedCacheForTests()
  fetchStub = vi.spyOn(global, 'fetch').mockImplementation(async () => new Response(fixtureRss(), { status: 200 }))
})

afterEach(() => {
  fetchStub.mockRestore()
  resetFeedCacheForTests()
})

// ── GET /programmes/:pid/episodes ────────────────────────────────────────────

describe('contract: programmes-episodes', () => {
  it('plain listing (heard + unheard entries)', async () => {
    const items = fixtureItems()
    const memory = newMemory()
    // Newest entry heard end-to-end; the third part-heard, so the fixture
    // carries a resume position and a last_played_at as well as an unheard row.
    memory.observe(items[0].pid, PROGRAMME, 1680, 1680)
    memory.markEof(items[0].pid)
    memory.observe(items[2].pid, PROGRAMME, 840, 1680)

    const app = await programmesApp(memory)
    const res = await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })
    expect(res.statusCode).toBe(200)
    await snapshot('programmes-episodes/plain', res.json())
    await app.close()
  })

  it('edition_of listing (anchor pid present)', async () => {
    const items = fixtureItems()
    const memory = newMemory()
    memory.observe(items[3].pid, PROGRAMME, 840, 1680)

    const app = await programmesApp(memory)
    const res = await app.inject({
      method: 'GET',
      url: `/programmes/${PROGRAMME}/episodes?edition_of=${items[0].pid}`,
    })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.episodes.some((e: any) => e.episode_pid === items[0].pid)).toBe(true)
    await snapshot('programmes-episodes/edition-of', body)
    await app.close()
  })

  it('limit=2000 listing (whole feed, for topic search)', async () => {
    const items = fixtureItems()
    const app = await programmesApp(newMemory())
    const res = await app.inject({
      method: 'GET',
      url: `/programmes/${PROGRAMME}/episodes?limit=2000`,
    })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.episodes.length).toBe(items.filter((i) => i.pid).length)
    await snapshot('programmes-episodes/limit-2000', body)
    await app.close()
  })
})

// ── POST /play ───────────────────────────────────────────────────────────────

describe('contract: play', () => {
  it('live radio (no on-demand identity)', async () => {
    advanceMediaTime = true
    setState({ state: 'playing', title: 'Radio 4', source: 'tier2', startedAt: STARTED_AT })
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier2',
        title: 'Radio 4',
        stream_url: 'https://example.invalid/r4.m3u8',
        programme_id: null,
        vpid: null,
        expires_at: null,
      }),
    })
    const app = await playApp(resolver)
    const res = await app.inject({
      method: 'POST',
      url: '/play',
      payload: { kind: 'live_radio', name: 'Radio 4' },
    })
    expect(res.statusCode).toBe(200)
    await snapshot('play/live-radio', res.json())
    await app.close()
  })

  it('tier1 on-demand (programme_id present)', async () => {
    advanceMediaTime = true
    // Tier 1 resolution composes `"<programme> — <episode>"` (tier1Rss.ts) and
    // the playing state is seeded with that ContentRef title until mpv's
    // media-title event replaces it; this case is the reply beating the event.
    setState({ state: 'playing', title: 'More or Less — Radio 4 episode 0', source: 'tier1', startedAt: STARTED_AT })
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier1',
        title: 'More or Less — Radio 4 episode 0',
        stream_url: 'https://example.invalid/m000zz00.mp3',
        programme_id: 'b006qshd',
        vpid: null,
        expires_at: null,
      }),
    })
    const app = await playApp(resolver)
    const res = await app.inject({
      method: 'POST',
      url: '/play',
      payload: { kind: 'audio', name: 'More or Less' },
    })
    expect(res.statusCode).toBe(200)
    await snapshot('play/tier1', res.json())
    await app.close()
  })
})

// ── POST /play/chosen ────────────────────────────────────────────────────────

const TIER1_CANDIDATE = {
  programme_id: 'b006qshd',
  title: 'More or Less',
  href: 'https://www.bbc.co.uk/programmes/b006qshd',
  source: 'tier1' as const,
  score: 0.9375, // f32-exact: the orchestrator echoes candidates back through f32
  phonetic: false,
}

function tier1ByPidResolver(): Resolver {
  return makeResolver({
    resolveContent: async () => ({
      tier: 'tier1',
      // Composed as tier1Rss.ts does: `"<programme> — <episode>"`.
      title: 'More or Less — Radio 4 episode 4',
      stream_url: 'https://example.invalid/m000zz04.mp3',
      programme_id: 'b006qshd',
      episode_pid: 'm000zz04',
      vpid: null,
      expires_at: null,
    } as Resolved),
  })
}

describe('contract: play-chosen', () => {
  // spec: content-resolution-service/a-resolver-shape-change-fails-the-resolver-s-tests-first
  it('tier1 by episode pid (programme_id + episode_pid)', async () => {
    // Reply beats mpv's media-title event: the composed ContentRef title.
    advanceMediaTime = true
    setState({ state: 'playing', title: 'More or Less — Radio 4 episode 4', source: 'tier1', startedAt: STARTED_AT })
    const app = await playApp(tier1ByPidResolver())
    const res = await app.inject({
      method: 'POST',
      url: '/play/chosen',
      payload: { ...TIER1_CANDIDATE, episode_pid: 'm000zz04' },
    })
    expect(res.statusCode).toBe(200)
    await snapshot('play-chosen/tier1-by-pid', res.json())
    await app.close()
  })

  it('tier1 by episode pid with the mpv media-title form of `title`', async () => {
    // Same request; mpv has already published the bare episode title, so the
    // body carries that instead of the ContentRef title. Both shapes are real
    // (the choice between them is an mpv race), so both are pinned.
    advanceMediaTime = true
    setState({ state: 'playing', title: 'Radio 4 episode 4', source: 'tier1', startedAt: STARTED_AT })
    const app = await playApp(tier1ByPidResolver())
    const res = await app.inject({
      method: 'POST',
      url: '/play/chosen',
      payload: { ...TIER1_CANDIDATE, episode_pid: 'm000zz04' },
    })
    expect(res.statusCode).toBe(200)
    await snapshot('play-chosen/tier1-by-pid-media-title', res.json())
    await app.close()
  })

  it('tier3 (programme_id, vpid, no episode_pid)', async () => {
    advanceMediaTime = true
    setState({ state: 'playing', title: 'The Infinite Monkey Cage', source: 'tier3', startedAt: STARTED_AT })
    const resolver = makeResolver({
      resolveContent: async () => ({
        tier: 'tier3',
        title: 'The Infinite Monkey Cage',
        stream_url: 'https://example.invalid/monkey.m3u8',
        programme_id: 'b00snr0w',
        vpid: 'p0k1n2m3',
        expires_at: '2026-09-12T18:04:05.000Z',
      }),
    })
    const app = await playApp(resolver)
    const res = await app.inject({
      method: 'POST',
      url: '/play/chosen',
      payload: {
        programme_id: 'b00snr0w',
        title: 'The Infinite Monkey Cage',
        href: 'https://www.bbc.co.uk/programmes/b00snr0w',
        source: 'tier3',
        score: 0.88,
        phonetic: false,
      },
    })
    expect(res.statusCode).toBe(200)
    await snapshot('play-chosen/tier3', res.json())
    await app.close()
  })
})

// ── GET /state ───────────────────────────────────────────────────────────────

describe('contract: state', () => {
  async function stateBody() {
    const app = await playApp(makeResolver())
    const res = await app.inject({ method: 'GET', url: '/state' })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    await app.close()
    return body
  }

  it('idle', async () => {
    setState({ state: 'idle' })
    await snapshot('state/idle', await stateBody())
  })

  it('playing on demand', async () => {
    setState({
      state: 'playing',
      title: 'More or Less',
      source: 'tier1',
      startedAt: STARTED_AT,
      mediaTime: 842.5,
      duration: 1680,
      programmeId: 'b006qshd',
      episodePid: 'm000zz04',
    })
    await snapshot('state/playing-on-demand', await stateBody())
  })

  it('playing live radio', async () => {
    setState({
      state: 'playing',
      title: 'Radio 4',
      source: 'tier2',
      startedAt: STARTED_AT,
      mediaTime: 120.25,
      duration: null,
      stationId: 'bbc_radio_fourfm',
    })
    await snapshot('state/playing-live', await stateBody())
  })

  it('paused', async () => {
    setState({
      state: 'paused',
      title: 'More or Less',
      source: 'tier1',
      startedAt: STARTED_AT,
      mediaTime: 300,
      duration: 1680,
      programmeId: 'b006qshd',
      episodePid: 'm000zz04',
    })
    await snapshot('state/paused', await stateBody())
  })

  it('stopped', async () => {
    // After POST /stop or end-of-file: identity gone, only the state remains.
    setState({ state: 'stopped' })
    await snapshot('state/stopped', await stateBody())
  })
})

// ── POST /seek ───────────────────────────────────────────────────────────────
//
// The route's wire shaping (`seekRoute.ts`: camelCase result → snake_case
// body, `mode` echoed for live_edge, the error object) is what is pinned here.
// Each stubbed `SeekResult` is one that `seek.ts` / `liveShimReopen.ts`
// actually return for that mode (cited per case). Variations that only change
// a value (`clamped`, `status`, `swapped`) are derived on the consumer side.

describe('contract: seek', () => {
  async function seekBody(payload: Record<string, unknown>) {
    const app = await playApp(makeResolver())
    const res = await app.inject({ method: 'POST', url: '/seek', payload })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    await app.close()
    return body
  }

  it('relative_on_demand (in-stream, unclamped)', async () => {
    // seek.ts relative_on_demand: `{ ok: true, positionS: target, clamped }`.
    vi.mocked(seekPlayback).mockResolvedValueOnce({ ok: true, positionS: 812, clamped: null })
    await snapshot('seek/on-demand', await seekBody({ delta_s: -30, mode: 'relative_on_demand' }))
  })

  it('relative_within_buffer (live forward, in-stream)', async () => {
    // seek.ts relative_within_buffer on the shim: `{ ok: true, status: 'seeked' }`.
    vi.mocked(seekPlayback).mockResolvedValueOnce({ ok: true, status: 'seeked' })
    await snapshot('seek/within-buffer', await seekBody({ delta_s: 30, mode: 'relative_within_buffer' }))
  })

  it('relative_back_from_live (rewind from the master, swapped onto the shim)', async () => {
    // liveShimReopen.ts swapMasterToShimAndSeekBody: `{ ok: true, rewoundS, swapped: true }`.
    vi.mocked(seekPlayback).mockResolvedValueOnce({ ok: true, rewoundS: 300, swapped: true })
    await snapshot('seek/rewind-from-live', await seekBody({ position_s: 300, mode: 'relative_back_from_live' }))
  })

  it('relative_back_from_live past the buffer (soft refusal, HTTP 200)', async () => {
    // seek.ts: `{ ok: false, error: { kind: 'seek_out_of_buffer', bufferedS } }`.
    vi.mocked(seekPlayback).mockResolvedValueOnce({
      ok: false,
      error: { kind: 'seek_out_of_buffer', bufferedS: 1800 },
    })
    await snapshot(
      'seek/rewind-out-of-buffer',
      await seekBody({ position_s: 7200, mode: 'relative_back_from_live' }),
    )
  })

  it('relative_back_from_live whose swap failed (internal, HTTP 200)', async () => {
    // liveShimReopen.ts swapMasterToShimAndSeekBody / shimToMasterInlineBody
    // catch: `{ ok: false, error: { kind: 'internal', message } }`. Not an
    // out-of-buffer refusal (live-rewind-lands-on-target).
    vi.mocked(seekPlayback).mockResolvedValueOnce({
      ok: false,
      error: { kind: 'internal', message: 'mpv replacement failed: spawn ENOENT' },
    })
    await snapshot(
      'seek/internal-error',
      await seekBody({ position_s: 300, mode: 'relative_back_from_live' }),
    )
  })

  it('live_edge (shim → master swap)', async () => {
    // liveShimReopen.ts shimToMasterInlineBody: `{ ok: true, swapped: true }`.
    vi.mocked(seekPlayback).mockResolvedValueOnce({ ok: true, swapped: true })
    await snapshot('seek/live-edge', await seekBody({ mode: 'live_edge' }))
  })

  it('absolute (restart an on-demand episode)', async () => {
    // seek.ts absolute: `{ ok: true, positionS }`.
    vi.mocked(seekPlayback).mockResolvedValueOnce({ ok: true, positionS: 0 })
    await snapshot('seek/absolute', await seekBody({ position_s: 0 }))
  })
})

// ── POST /unpause ────────────────────────────────────────────────────────────

describe('contract: unpause', () => {
  it('playing', async () => {
    setState({
      state: 'playing',
      title: 'More or Less',
      source: 'tier1',
      startedAt: STARTED_AT,
      mediaTime: 300,
      duration: 1680,
      programmeId: 'b006qshd',
      episodePid: 'm000zz04',
    })
    const app = await playApp(makeResolver())
    const res = await app.inject({ method: 'POST', url: '/unpause' })
    expect(res.statusCode).toBe(200)
    await snapshot('unpause/playing', res.json())
    await app.close()
  })
})

// ── POST /resolve/candidates and POST /resolve/chosen ────────────────────────

describe('contract: resolve', () => {
  // spec: content-resolution-service/candidate-listing-returns-ranked-input-candidates-without-choosing
  it('candidates', async () => {
    const app = await resolveApp(makeResolver({
      searchAudio: async () => ({
        candidates: [
          {
            programme_id: 'b006qshd',
            title: 'More or Less',
            href: 'https://www.bbc.co.uk/programmes/b006qshd',
            source: 'tier1',
            score: 0.9375, // f32-exact: the orchestrator echoes candidates back through f32
            phonetic: false,
          },
          {
            programme_id: 'b00snr0w',
            title: 'More or Less: Behind the Stats',
            href: 'https://www.bbc.co.uk/programmes/b00snr0w',
            source: 'tier3',
            score: 0.61,
            phonetic: false,
          },
        ],
        rankPathPre: 'merged',
        tier1Count: 1,
        tier3Count: 1,
        programmesIndexCount: 0,
        tier3BrandsProbed: 1,
        tier3BrandsPromoted: 1,
        shortCircuitedTier3: false,
        chosenProgrammeId: 'b006qshd',
      }),
    }))
    const res = await app.inject({ method: 'POST', url: '/resolve/candidates', payload: { name: 'more or less' } })
    expect(res.statusCode).toBe(200)
    await snapshot('resolve-candidates/basic', res.json())
    await app.close()
  })

  it('chosen tier1', async () => {
    const app = await resolveApp(tier1ByPidResolver())
    const res = await app.inject({
      method: 'POST',
      url: '/resolve/chosen',
      payload: { ...TIER1_CANDIDATE, episode_pid: 'm000zz04' },
    })
    expect(res.statusCode).toBe(200)
    await snapshot('resolve-chosen/tier1', res.json())
    await app.close()
  })
})

// ── GET /catalog/match ───────────────────────────────────────────────────────

describe('contract: catalog-match', () => {
  async function catalogMatchApp() {
    setCatalogCache(new Map([
      ['b006qshd', {
        programme_id: 'b006qshd',
        title: 'More or Less',
        feed_url: 'https://podcasts.files.bbci.co.uk/b006qshd.rss',
        network_id: 'radio4',
        last_publish_date: '2026-09-11T00:00:00Z',
        title_phonetic: phoneticEncode('More or Less'),
      }],
    ]))
    setProgrammesIndex(new Map([
      ['b006qptc', {
        programme_id: 'b006qptc',
        title: 'World at One',
        kind: 'brand' as const,
        network_id: 'radio4',
        first_broadcast_date: '',
        title_phonetic: phoneticEncode('World at One'),
      }],
    ]))
    const app = Fastify()
    registerCatalogMatchRoute(app)
    await app.ready()
    return app
  }

  afterEach(() => {
    setCatalogCache(new Map())
    setProgrammesIndex(new Map())
  })

  it('directory hit', async () => {
    const app = await catalogMatchApp()
    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=more%20or%20less' })
    expect(res.statusCode).toBe(200)
    await snapshot('catalog-match/directory', res.json())
    await app.close()
  })

  it('programmes-index hit', async () => {
    const app = await catalogMatchApp()
    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=the%20world%20at%20one' })
    expect(res.statusCode).toBe(200)
    await snapshot('catalog-match/programmes-index', res.json())
    await app.close()
  })
})

// ── Error envelopes ──────────────────────────────────────────────────────────

describe('contract: errors', () => {
  it('unknown_entity (404 from /play/chosen)', async () => {
    const app = await playApp(makeResolver({
      resolveContent: async () => {
        throw new ResolverError('unknown_entity', 404, 'No episode m000zzzz in programme b006qshd')
      },
    }))
    const res = await app.inject({
      method: 'POST',
      url: '/play/chosen',
      payload: { ...TIER1_CANDIDATE, episode_pid: 'm000zzzz' },
    })
    expect(res.statusCode).toBe(404)
    await snapshot('errors/unknown_entity', res.json())
    await app.close()
  })

  it('upstream_bad (502 from a non-ResolverError throw)', async () => {
    const app = await playApp(makeResolver({
      resolveContent: async () => { throw new Error('tier1 feed fetch failed: 503') },
    }))
    const res = await app.inject({ method: 'POST', url: '/play/chosen', payload: TIER1_CANDIDATE })
    expect(res.statusCode).toBe(502)
    await snapshot('errors/upstream_bad', res.json())
    await app.close()
  })

  it('vpn_unavailable (503 from /play/chosen when the exit is not UK-eligible)', async () => {
    const app = await playApp(makeResolver({
      resolveContent: async () => {
        throw new ResolverError('vpn_unavailable', 503, 'Resolver VPN is not connected to a UK endpoint')
      },
    }))
    const res = await app.inject({
      method: 'POST',
      url: '/play/chosen',
      payload: { ...TIER1_CANDIDATE, episode_pid: 'm000zzzz' },
    })
    expect(res.statusCode).toBe(503)
    await snapshot('errors/vpn_unavailable', res.json())
    await app.close()
  })

  it('validation (400 from the listing route)', async () => {
    const app = await programmesApp(newMemory())
    const res = await app.inject({ method: 'GET', url: '/programmes/NOT-A-PID/episodes' })
    expect(res.statusCode).toBe(400)
    await snapshot('errors/validation', res.json())
    await app.close()
  })
})
