/**
 * The live-radio rewind shim, pinned through /seek (registerSeekRoute + Fastify
 * inject) and the Player's exported functions against a fake mpv serving real
 * IPC on a unix socket (tests/support/fakeMpv.ts).
 *
 * Covers: the master → shim rewind swap, rewinds already on the shim,
 * back-to-live, forward seeks within the buffer / past the edge, the automatic
 * shim → live swap near the snapshot edge (only the HEAD probe's `fetch` is
 * faked), the EOF retry, and the seek arithmetic the shim shares with
 * on-demand content (the assertions of seekPlaybackBody / seekLiveEdge /
 * liveShimReopen .test.ts, whose seams refactor unit A deletes).
 *
 * Programme step 1 (.scratch/architecture-debt-survey/07-…, "Step 1 — test
 * harness"): the refactor units must leave this file byte-for-byte unchanged,
 * so it imports only the Player's exported functions, init* config and the
 * seek route, and mocks only process/timer/network boundaries.
 *
 * Every swap starts from `playing`. Deliberately NOT pinned here (step 2 of
 * openspec/changes/resolver-playback-pause-and-respawn-fixes changes them):
 * a swap while paused (row H), the stall ledger across a resolver swap (row F),
 * the transient state an intentional kill writes mid-swap (row D), and
 * collisions with a booked watchdog respawn (row E).
 */
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, advance, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerSeekRoute } from '../../../src/seekRoute.js'

// ── Fixtures ──────────────────────────────────────────────────────────────────

const STATION = 'bbc_radio_fourfm'
// BBC's live HLS bases, as the resolver reads them (env override, else the default).
const UK_BASE = (process.env.RADIOBOX_LIVE_HLS_BASE_URL
  ?? process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks').replace(/\/$/, '')
const WW_BASE = (process.env.RADIOBOX_LIVE_HLS_BASE_URL_WW
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/cfs').replace(/\/$/, '')
const UK_MASTER_URL = `${UK_BASE}/${STATION}.m3u8`
const WW_MASTER_URL = `${WW_BASE}/${STATION}.m3u8`
const SHIM_URL = `http://127.0.0.1:${parseInt(process.env.PORT ?? '3000', 10)}/live-shim/${STATION}.m3u8`
const WW_SHIM_URL = `${SHIM_URL}?feed=ww`

/** Live radio as /play builds it (resolvedToContentRef). */
const LIVE_UK: ContentRef = {
  url: UK_MASTER_URL,
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  cookieRequired: false,
  stationId: STATION,
}
const LIVE_WW: ContentRef = { ...LIVE_UK, url: WW_MASTER_URL }

const EPISODE: ContentRef = {
  url: 'https://media.example.invalid/podcasts/episode-1.mp3',
  title: 'Episode 1',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
}

const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

// ── The network boundary: the auto-swap's HEAD probe ─────────────────────────

interface ProbeCall { url: string; method: string | undefined }
let probeCalls: ProbeCall[] = []
let probeAnswer: () => Promise<Response> = async () => new Response(null, { status: 200 })

function stubProbe(): void {
  probeCalls = []
  probeAnswer = async () => new Response(null, { status: 200 })
  vi.stubGlobal('fetch', vi.fn(async (input: unknown, init?: { method?: string }) => {
    probeCalls.push({ url: String(input), method: init?.method })
    return probeAnswer()
  }))
}

// ── Helpers ───────────────────────────────────────────────────────────────────

let app: FastifyInstance

function seek(body: Record<string, unknown>) {
  return drive(app.inject({ method: 'POST', url: '/seek', payload: body }))
}

/** Every future shim child reports this snapshot duration. */
function shimDuration(durationS: number): void {
  fakeMpv.onSpawn((c) => {
    if (isShim(c)) c.setProperty('duration', durationS)
  })
}

/** Play `ref` and wait until the Player reports `playing`. */
async function playing(ref: ContentRef): Promise<FakeMpvChild> {
  await drive(startPlayback(ref))
  const child = fakeMpv.latest()
  await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
  await flushIo()
  expect(getState().state).toBe('playing')
  return child
}

/** Play live `ref` on its master URL, rewind `positionS` onto the shim; returns the playing shim child. */
async function onShim(ref: ContentRef, positionS = 600): Promise<FakeMpvChild> {
  await playing(ref)
  const res = await seek({ mode: 'relative_back_from_live', position_s: positionS })
  expect(res.statusCode).toBe(200)
  const shim = fakeMpv.latest()
  expect(isShim(shim)).toBe(true)
  await flushIo()
  expect(getState().state).toBe('playing')
  return shim
}

beforeAll(async () => {
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
  app = Fastify()
  registerSeekRoute(app)
  await app.ready()
})

afterAll(async () => {
  await app.close()
})

afterEach(async () => {
  await drive(stopPlayback())
  vi.useRealTimers()
  vi.unstubAllGlobals()
  fakeMpv.reset()
})

function setup(): void {
  useFakeClock()
  stubProbe()
  fakeMpv.defaults({ autoPlay: true })
}

// ── Rewind from live: the master → shim swap ─────────────────────────────────

describe('rewind from live (relative_back_from_live on the master URL)', () => {
  // spec: live-radio/removed-laptop-local-playback-target-is-rejected
  // spec: playback/seek-relative-1800-while-playing-bbc-live-at-live-edge-swaps-to-shim
  it('kills the master mpv and spawns the shim URL positioned position_s before its end (--start=-N), with no seek IPC', async () => {
    setup()
    shimDuration(21_600)
    const master = await playing(LIVE_UK)

    const res = await seek({ mode: 'relative_back_from_live', position_s: 1800 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, rewound_s: 1800, swapped: true })
    expect(fakeMpv.children).toHaveLength(2)
    expect(master.signals).toEqual(['SIGTERM'])
    expect(master.exited).toBe(true)
    const shim = fakeMpv.latest()
    expect(shim.url).toBe(SHIM_URL)
    expect(shim.arg('--start')).toBe('-1800')
    expect(shim.sent('seek')).toEqual([])
    expect(master.sent('seek')).toEqual([])
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', title: 'BBC Radio 4', source: 'tier2', stationId: STATION, duration: 21_600 })
  })

  it('clamps to the start of the snapshot when position_s exceeds it, reporting the real rewind', async () => {
    setup()
    shimDuration(3600)
    await playing(LIVE_UK)

    const res = await seek({ mode: 'relative_back_from_live', position_s: 5000 })

    expect(res.json()).toEqual({ ok: true, rewound_s: 3600, swapped: true })
    // mpv clamps a --start before the snapshot's start to its oldest point.
    expect(fakeMpv.latest().arg('--start')).toBe('-5000')
    expect(fakeMpv.latest().sent('seek')).toEqual([])
  })

  // mpv reads `--start=-0` as 0 from the START (verified on mpv 0.40 against
  // the real shim: time-pos 0 of 21600), i.e. the oldest point, ~6 h back. A
  // live restart in a programme's first second sends position_s 0.
  it('position_s 0 lands 1 s behind the end, never --start=-0 (the oldest point)', async () => {
    setup()
    shimDuration(21_600)
    await playing(LIVE_UK)

    const res = await seek({ mode: 'relative_back_from_live', position_s: 0 })

    expect(res.json()).toEqual({ ok: true, rewound_s: 0, swapped: true })
    expect(fakeMpv.latest().arg('--start')).toBe('-1')
  })

  // spec: live-radio/rewind-works-while-the-egress-is-not-uk-eligible
  it('carries a WW session onto a ?feed=ww shim URL', async () => {
    setup()
    shimDuration(5400)
    await playing(LIVE_WW)

    const res = await seek({ mode: 'relative_back_from_live', position_s: 60 })

    expect(res.json()).toEqual({ ok: true, rewound_s: 60, swapped: true })
    expect(fakeMpv.latest().url).toBe(WW_SHIM_URL)
    expect(fakeMpv.latest().arg('--start')).toBe('-60')
    expect(fakeMpv.latest().sent('seek')).toEqual([])
  })

  // Prod 2026-11-03 16:45 (turn 85cf05ec): the shim manifest was slow, mpv had
  // not reported its duration inside the 5 s wait, the swap answered ok:false
  // and left the unpositioned shim playing from its oldest point, 6 h back
  // (Woman's Hour). The target is now carried on the spawn, so a slow
  // duration report delays the start but never moves it.
  it('still lands on the target when the shim reports no duration within 5 s: ok, requested rewound_s, positioned spawn', async () => {
    setup()
    await playing(LIVE_UK)

    const res = await seek({ mode: 'relative_back_from_live', position_s: 300 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, rewound_s: 300, swapped: true })
    expect(fakeMpv.children).toHaveLength(2)
    const shim = fakeMpv.latest()
    expect(shim.url).toBe(SHIM_URL)
    expect(shim.arg('--start')).toBe('-300')
    expect(shim.sent('seek')).toEqual([])
  })

  it('via relative_within_buffer with a negative delta: swaps onto the shim and reports status seeked', async () => {
    setup()
    shimDuration(21_600)
    await playing(LIVE_UK)

    const res = await seek({ mode: 'relative_within_buffer', delta_s: -300 })

    expect(res.json()).toEqual({ ok: true, rewound_s: 300, status: 'seeked' })
    expect(fakeMpv.latest().url).toBe(SHIM_URL)
    expect(fakeMpv.latest().arg('--start')).toBe('-300')
    expect(fakeMpv.latest().sent('seek')).toEqual([])
  })
})

// ── Rewind again, already on the shim: a pure IPC seek ───────────────────────

describe('rewind while already on the shim', () => {
  // spec: live-radio/subsequent-rewind-within-the-same-shim-session-is-a-pure-seek
  it('seeks relative on the same mpv, bounded by time-pos (the VOD-shaped snapshot)', async () => {
    setup()
    shimDuration(21_600)
    const shim = await onShim(LIVE_UK)
    shim.setProperty('seekable', true)
    shim.setProperty('time-pos', 21_500)

    const res = await seek({ mode: 'relative_back_from_live', position_s: 1800 })

    expect(res.json()).toEqual({ ok: true, rewound_s: 1800 })
    expect(fakeMpv.children).toHaveLength(2)
    expect(shim.signals).toEqual([])
    expect(shim.sent('seek')).toEqual([['seek', -1800, 'relative']])
  })

  // spec: playback/post-seek-with-relative-back-from-live-past-the-rewind-window
  it('refuses seek_out_of_buffer when position_s exceeds time-pos, without seeking', async () => {
    setup()
    shimDuration(21_600)
    const shim = await onShim(LIVE_UK)
    shim.setProperty('seekable', true)
    shim.setProperty('time-pos', 100)
    const seeksBefore = shim.sent('seek').length

    const res = await seek({ mode: 'relative_back_from_live', position_s: 1800 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'seek_out_of_buffer', buffered_s: 100 } })
    expect(shim.sent('seek')).toHaveLength(seeksBefore)
    expect(fakeMpv.children).toHaveLength(2)
  })

  it('via relative_within_buffer with a negative delta: relative seek, status seeked', async () => {
    setup()
    shimDuration(21_600)
    const shim = await onShim(LIVE_UK)
    shim.setProperty('seekable', true)
    shim.setProperty('time-pos', 10_000)

    const res = await seek({ mode: 'relative_within_buffer', delta_s: -300 })

    expect(res.json()).toEqual({ ok: true, rewound_s: 300, status: 'seeked' })
    expect(shim.sent('seek')).toEqual([['seek', -300, 'relative']])
    expect(fakeMpv.children).toHaveLength(2)
  })
})

// ── Back to live: live_edge ───────────────────────────────────────────────────

describe('back to live (live_edge)', () => {
  // spec: playback/back-to-live-while-playing-bbc-live-swaps-from-shim-to-master-url
  // spec: playback/post-seek-with-mode-live-edge-swaps-shim-master-url
  it('from the shim: kills it and spawns the master URL, with no probe', async () => {
    setup()
    shimDuration(21_600)
    const shim = await onShim(LIVE_UK)
    // A user-requested swap commits unconditionally: an unreachable probe target changes nothing.
    probeAnswer = async () => { throw new Error('network down') }

    const res = await seek({ mode: 'live_edge' })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    expect(shim.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(3)
    const master = fakeMpv.latest()
    expect(master.url).toBe(UK_MASTER_URL)
    expect(master.arg('--start')).toBeUndefined()
    expect(probeCalls).toEqual([])
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', stationId: STATION, title: 'BBC Radio 4' })
  })

  // spec: live-radio/rewind-works-while-the-egress-is-not-uk-eligible
  it('from a WW shim: back onto the WW master', async () => {
    setup()
    shimDuration(5400)
    await onShim(LIVE_WW)

    const res = await seek({ mode: 'live_edge' })

    expect(res.json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    expect(fakeMpv.latest().url).toBe(WW_MASTER_URL)
  })

  it('a second swap right after it goes through: a rewind reaches the shim again', async () => {
    setup()
    shimDuration(21_600)
    await onShim(LIVE_UK)
    expect((await seek({ mode: 'live_edge' })).json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    await flushIo()
    expect(getState().state).toBe('playing')

    const res = await seek({ mode: 'relative_back_from_live', position_s: 600 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, rewound_s: 600, swapped: true })
    expect(fakeMpv.children).toHaveLength(4)
    expect(fakeMpv.latest().url).toBe(SHIM_URL)
  })

  // spec: playback/post-seek-with-mode-live-edge-on-already-live-playback-is-a-no-op
  // spec: live-radio/back-to-live-when-already-on-the-master-live-url-is-a-no-op
  it('on the master already: a no-op, swapped false', async () => {
    setup()
    const master = await playing(LIVE_UK)

    const res = await seek({ mode: 'live_edge' })

    expect(res.json()).toEqual({ ok: true, swapped: false, mode: 'live_edge' })
    expect(fakeMpv.children).toHaveLength(1)
    expect(master.signals).toEqual([])
  })

  it('on on-demand content: 409 no_active_live_playback', async () => {
    setup()
    await playing(EPISODE)

    const res = await seek({ mode: 'live_edge' })

    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_live_playback' } })
    expect(fakeMpv.children).toHaveLength(1)
  })

  it('after a stop on the shim: 409 no_active_live_playback, nothing spawned', async () => {
    setup()
    shimDuration(5400)
    await onShim(LIVE_UK)
    await drive(stopPlayback())
    expect(getState().state).toBe('idle')

    const res = await seek({ mode: 'live_edge' })

    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_live_playback' } })
    expect(fakeMpv.children).toHaveLength(2)
  })
})

// ── Forward on live: relative_within_buffer ──────────────────────────────────

describe('forward on live (relative_within_buffer, positive delta)', () => {
  it('on the shim, inside the buffer: relative seek on the same mpv, status seeked with the new position', async () => {
    setup()
    shimDuration(21_600)
    const shim = await onShim(LIVE_UK)
    shim.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: 0, end: 21_600 }] })
    shim.setProperty('time-pos', 10_000)
    shim.respond('seek', (_cmd, c) => { c.setProperty('time-pos', 10_060); return undefined })

    const res = await seek({ mode: 'relative_within_buffer', delta_s: 60 })

    expect(res.json()).toEqual({ ok: true, status: 'seeked', position_s: 10_060 })
    expect(shim.sent('seek')).toEqual([['seek', 60, 'relative']])
    expect(fakeMpv.children).toHaveLength(2)
  })

  it('on the shim, at or past the buffer end: swaps to the master, status swapped_to_live', async () => {
    setup()
    shimDuration(21_600)
    const shim = await onShim(LIVE_UK)
    shim.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: 0, end: 21_600 }] })
    shim.setProperty('time-pos', 21_580)
    const seeksBefore = shim.sent('seek').length

    const res = await seek({ mode: 'relative_within_buffer', delta_s: 60 })

    expect(res.json()).toEqual({ ok: true, status: 'swapped_to_live' })
    expect(shim.sent('seek')).toHaveLength(seeksBefore)
    expect(shim.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(3)
    expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', stationId: STATION })
  })

  it('on the master: already at the live edge, no seek sent', async () => {
    setup()
    const master = await playing(LIVE_UK)

    const res = await seek({ mode: 'relative_within_buffer', delta_s: 60 })

    expect(res.json()).toEqual({ ok: true, status: 'at_live_edge' })
    expect(master.sent('seek')).toEqual([])
    expect(fakeMpv.children).toHaveLength(1)
  })

  it('on on-demand content: 409 no_active_live_playback', async () => {
    setup()
    await playing(EPISODE)

    const res = await seek({ mode: 'relative_within_buffer', delta_s: 60 })

    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_live_playback' } })
  })
})

// ── Automatic shim → live swap near the snapshot edge ────────────────────────

describe('automatic shim → live swap (duration - time-pos under the 45 s threshold)', () => {
  it('probes the master with HEAD and, when reachable, swaps the shim for the master', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK)

    shim.emitProperty('playback-time', 5400 - 30)
    await advance(2000)

    expect(probeCalls).toEqual([{ url: UK_MASTER_URL, method: 'HEAD' }])
    expect(shim.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(3)
    const master = fakeMpv.latest()
    expect(master.url).toBe(UK_MASTER_URL)
    expect(master.arg('--start')).toBeUndefined()
    expect(getState()).toMatchObject({ state: 'playing', stationId: STATION, title: 'BBC Radio 4' })
  })

  it('a second swap right after it goes through: a rewind reaches the shim again', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK)
    shim.emitProperty('playback-time', 5400 - 30)
    await advance(2000)
    expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)
    expect(getState().state).toBe('playing')

    const res = await seek({ mode: 'relative_back_from_live', position_s: 600 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, rewound_s: 600, swapped: true })
    expect(fakeMpv.children).toHaveLength(4)
    expect(fakeMpv.latest().url).toBe(SHIM_URL)
  })

  // spec: live-radio/rewind-works-while-the-egress-is-not-uk-eligible
  it('a WW shim probes and swaps onto the WW master', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_WW)

    shim.emitProperty('playback-time', 5400 - 30)
    await advance(2000)

    expect(probeCalls).toEqual([{ url: WW_MASTER_URL, method: 'HEAD' }])
    expect(fakeMpv.latest().url).toBe(WW_MASTER_URL)
  })

  it('a burst of near-edge updates in one socket write swaps once', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK)

    const id = shim.observedId('playback-time')
    shim.writeRaw(
      [0, 0.1, 0.2, 0.3, 0.4]
        .map((d) => JSON.stringify({ event: 'property-change', id, name: 'playback-time', data: 5400 - 30 + d }) + '\n')
        .join(''),
    )
    await advance(2000)

    expect(probeCalls).toHaveLength(1)
    expect(fakeMpv.children).toHaveLength(3)
    expect(shim.signals).toEqual(['SIGTERM'])
  })

  // spec: playback/auto-swap-does-not-fire-when-the-user-is-rewound-mid-snapshot
  // spec: live-radio/rewound-listener-mid-snapshot-is-not-auto-swapped
  it('does not fire while the listener is well behind the snapshot edge', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK)

    shim.emitProperty('playback-time', 2700)
    await advance(2000)

    expect(probeCalls).toEqual([])
    expect(fakeMpv.children).toHaveLength(2)
    expect(shim.signals).toEqual([])
    expect(getState().state).toBe('playing')
  })

  it('does not fire for on-demand content near its end', async () => {
    setup()
    fakeMpv.defaults({ properties: { duration: 3600 } })
    const child = await playing(EPISODE)

    child.emitProperty('playback-time', 3570)
    await advance(2000)

    expect(probeCalls).toEqual([])
    expect(fakeMpv.children).toHaveLength(1)
    expect(child.signals).toEqual([])
  })

  // spec: playback/auto-swap-does-not-fire-on-master-url-playback
  it('does not fire on the master URL', async () => {
    setup()
    fakeMpv.defaults({ properties: { duration: 5400 } })
    const master = await playing(LIVE_UK)

    master.emitProperty('playback-time', 5400 - 30)
    await advance(2000)

    expect(probeCalls).toEqual([])
    expect(fakeMpv.children).toHaveLength(1)
  })

  it('when the master is unreachable, keeps the shim playing', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK)
    probeAnswer = async () => new Response(null, { status: 503 })

    shim.emitProperty('playback-time', 5400 - 30)
    await advance(2000)

    expect(probeCalls).toEqual([{ url: UK_MASTER_URL, method: 'HEAD' }])
    expect(fakeMpv.children).toHaveLength(2)
    expect(shim.signals).toEqual([])
    expect(getState().state).toBe('playing')
  })
})

// ── EOF retry at the stale snapshot edge ─────────────────────────────────────

// A short rewind lands inside the 45 s end zone: it used to swap straight back
// to live on placement, so "rewind 30 seconds" never played the rewound audio.
// The zone now shrinks with the placement: min(45, max(5, floor(position_s / 4)))
// (live-rewind-lands-on-target, .scratch/live-rewind-position-loss/02).
describe('a short rewind plays before the end-zone swap (late swap)', () => {
  it('rewind 30 s from live: no swap on placement; it fires once playback is inside the 7 s zone', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK, 30)

    shim.emitProperty('playback-time', 5400 - 30)
    await advance(2000)
    expect(probeCalls).toEqual([])
    expect(fakeMpv.children).toHaveLength(2)
    expect(getState().state).toBe('playing')

    shim.emitProperty('playback-time', 5400 - 8)
    await advance(2000)
    expect(probeCalls).toEqual([])
    expect(fakeMpv.children).toHaveLength(2)

    // floor(30 / 4) = 7: exactly 7 s left is not yet inside the zone.
    shim.emitProperty('playback-time', 5400 - 7)
    await advance(2000)
    expect(probeCalls).toEqual([])

    shim.emitProperty('playback-time', 5400 - 6.9)
    await advance(2000)
    expect(probeCalls).toEqual([{ url: UK_MASTER_URL, method: 'HEAD' }])
    expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)
  })

  it('rewind 100 s: the zone is 25 s', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK, 100)

    shim.emitProperty('playback-time', 5400 - 30)
    await advance(2000)
    expect(probeCalls).toEqual([])

    shim.emitProperty('playback-time', 5400 - 24)
    await advance(2000)
    expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)
  })

  it('a very short rewind (8 s) gets the 5 s minimum zone', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK, 8)

    shim.emitProperty('playback-time', 5400 - 5)
    await advance(2000)
    expect(probeCalls).toEqual([])

    shim.emitProperty('playback-time', 5400 - 4.9)
    await advance(2000)
    expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)
  })

  it('a rewind of 3 min or more keeps the 45 s zone', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK, 180)

    shim.emitProperty('playback-time', 5400 - 46)
    await advance(2000)
    expect(probeCalls).toEqual([])

    shim.emitProperty('playback-time', 5400 - 44)
    await advance(2000)
    expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)
  })
})

describe('EOF on the shim near its edge (the retry after a failed auto-swap)', () => {
  it('swaps to the master unconditionally, without probing again', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK)
    probeAnswer = async () => { throw new Error('network down') }
    shim.emitProperty('playback-time', 5400 - 10)
    await advance(100)
    expect(probeCalls).toHaveLength(1)
    expect(fakeMpv.children).toHaveLength(2)

    shim.emitProperty('eof-reached', true)
    await advance(2000)

    expect(probeCalls).toHaveLength(1)
    expect(shim.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(3)
    expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)
    expect(getState()).toMatchObject({ state: 'playing', stationId: STATION })
  })

  // spec: live-radio/rewind-works-while-the-egress-is-not-uk-eligible
  it('a WW shim retries onto the WW master', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_WW)
    probeAnswer = async () => new Response(null, { status: 503 })
    shim.emitProperty('playback-time', 5400 - 10)
    await advance(100)

    shim.emitProperty('eof-reached', true)
    await advance(2000)

    expect(fakeMpv.latest().url).toBe(WW_MASTER_URL)
  })

  it('does not start a second swap while the auto-swap probe is still in flight', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK)
    let answer!: (r: Response) => void
    probeAnswer = () => new Promise<Response>((resolve) => { answer = resolve })
    shim.emitProperty('playback-time', 5400 - 10)
    await advance(100)
    expect(probeCalls).toHaveLength(1)

    shim.emitProperty('eof-reached', true)
    await advance(1900)
    expect(fakeMpv.children).toHaveLength(2)
    expect(shim.signals).toEqual([])

    answer(new Response(null, { status: 200 }))
    await advance(2000)
    expect(fakeMpv.children).toHaveLength(3)
    await advance(2000)

    expect(fakeMpv.children).toHaveLength(3)
    expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)
    expect(fakeMpv.latest().signals).toEqual([])
    expect(shim.signals).toEqual(['SIGTERM'])
  })

  it('an EOF on the shim far from its edge ends playback (stopped), no swap', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK)
    shim.emitProperty('playback-time', 2700)
    await flushIo()

    shim.emitProperty('eof-reached', true)
    await advance(2000)

    expect(getState().state).toBe('stopped')
    expect(fakeMpv.children).toHaveLength(2)
    expect(probeCalls).toEqual([])
  })

  it('an EOF on on-demand content near its end ends playback (stopped), no swap', async () => {
    setup()
    fakeMpv.defaults({ properties: { duration: 3600 } })
    const child = await playing(EPISODE)
    child.emitProperty('playback-time', 3595)
    await flushIo()

    child.emitProperty('eof-reached', true)
    await advance(100)

    expect(getState().state).toBe('stopped')
    expect(fakeMpv.children).toHaveLength(1)
    expect(child.signals).toEqual([])
  })
})

// ── The seek arithmetic the shim path shares (no station, or no VOD shape) ───

describe('relative_back_from_live without the VOD shape: seekable-ranges headroom and the post-check', () => {
  // spec: playback/pre-check-refuses-a-seek-beyond-seekable-ranges
  it('refuses seek_out_of_buffer when the request exceeds time-pos - earliest range start, without seeking', async () => {
    setup()
    const child = await playing(EPISODE)
    child.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: 0, end: 1500 }] })
    child.setProperty('time-pos', 1000)

    const res = await seek({ mode: 'relative_back_from_live', position_s: 3000 })

    expect(res.json()).toEqual({ ok: false, error: { kind: 'seek_out_of_buffer', buffered_s: 1000 } })
    expect(child.sent('seek')).toEqual([])
  })

  it('seeks relative and reports the measured rewind when it lands', async () => {
    setup()
    const child = await playing(EPISODE)
    child.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: 0, end: 21_600 }] })
    child.setProperty('time-pos', 21_570)
    child.setProperty('playback-time', 21_570)
    child.respond('seek', (_cmd, c) => { c.setProperty('playback-time', 18_600); return undefined }, { once: true })

    const res = await seek({ mode: 'relative_back_from_live', position_s: 3000 })

    expect(res.json()).toEqual({ ok: true, rewound_s: 2970 })
    expect(child.sent('seek')).toEqual([['seek', -3000, 'relative']])
  })

  it('restores the live edge and refuses when mpv delivered under 80 % of the rewind', async () => {
    setup()
    const child = await playing(EPISODE)
    child.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: 0, end: 6000 }] })
    child.setProperty('time-pos', 5000)
    child.setProperty('playback-time', 5000)
    child.respond('seek', (_cmd, c) => { c.setProperty('playback-time', 4000); return undefined }, { once: true })

    const res = await seek({ mode: 'relative_back_from_live', position_s: 3000 })

    expect(res.json()).toEqual({ ok: false, error: { kind: 'seek_out_of_buffer', buffered_s: 1000 } })
    expect(child.sent('seek')).toEqual([['seek', -3000, 'relative'], ['seek', 0, 'absolute-percent+exact']])
  })

  it('with the cache state unavailable, seeks anyway and reports the measured rewind', async () => {
    setup()
    const child = await playing(EPISODE)
    child.setProperty('playback-time', 5000)
    child.respond('seek', (_cmd, c) => { c.setProperty('playback-time', 2100); return undefined }, { once: true })

    const res = await seek({ mode: 'relative_back_from_live', position_s: 3000 })

    expect(res.json()).toEqual({ ok: true, rewound_s: 2900 })
    expect(child.sent('seek')).toEqual([['seek', -3000, 'relative']])
  })

  it('after a stop: 409 no_active_playback', async () => {
    setup()
    await playing(EPISODE)
    await drive(stopPlayback())

    const res = await seek({ mode: 'relative_back_from_live', position_s: 60 })

    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_playback' } })
  })
})

describe('absolute and relative_on_demand seeks', () => {
  // spec: playback/restart-while-current-provider-is-bbc-on-demand-seeks-resolver-to-0
  // spec: playback/post-seek-with-absolute-position-0-on-an-on-demand-episode
  it('absolute: seek <n> absolute, echoing position_s', async () => {
    setup()
    const child = await playing(EPISODE)

    const res = await seek({ position_s: 0 })

    expect(res.json()).toEqual({ ok: true, position_s: 0 })
    expect(child.sent('seek')).toEqual([['seek', 0, 'absolute']])
  })

  it('relative_on_demand past the end clamps to duration - 2 and signals end', async () => {
    setup()
    const child = await playing(EPISODE)
    child.setProperty('time-pos', 1700)
    child.setProperty('duration', 1800)

    const res = await seek({ mode: 'relative_on_demand', delta_s: 300 })

    expect(res.json()).toEqual({ ok: true, position_s: 1798, clamped: 'end' })
    expect(child.sent('seek')).toEqual([['seek', 1798, 'absolute']])
  })

  it('relative_on_demand before the start clamps to 0 and signals begin', async () => {
    setup()
    const child = await playing(EPISODE)
    child.setProperty('time-pos', 60)
    child.setProperty('duration', 1800)

    const res = await seek({ mode: 'relative_on_demand', delta_s: -300 })

    expect(res.json()).toEqual({ ok: true, position_s: 0, clamped: 'begin' })
    expect(child.sent('seek')).toEqual([['seek', 0, 'absolute']])
  })

  it('relative_on_demand mid-episode: clamped null', async () => {
    setup()
    const child = await playing(EPISODE)
    child.setProperty('time-pos', 600)
    child.setProperty('duration', 1800)

    const res = await seek({ mode: 'relative_on_demand', delta_s: 300 })

    expect(res.json()).toEqual({ ok: true, position_s: 900, clamped: null })
  })

  // spec: playback/post-seek-with-relative-on-demand-on-a-live-session-returns-wrong-kind
  it('relative_on_demand on live radio: 409 wrong_kind, expected on_demand', async () => {
    setup()
    const master = await playing(LIVE_UK)

    const res = await seek({ mode: 'relative_on_demand', delta_s: -180 })

    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'wrong_kind', expected: 'on_demand' } })
    expect(master.sent('seek')).toEqual([])
  })

  // spec: playback/post-seek-with-relative-on-demand-on-a-live-session-returns-wrong-kind
  it('relative_on_demand on the shim: 409 wrong_kind', async () => {
    setup()
    shimDuration(5400)
    await onShim(LIVE_UK)

    const res = await seek({ mode: 'relative_on_demand', delta_s: -180 })

    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'wrong_kind', expected: 'on_demand' } })
  })

  it('relative_on_demand after a stop: 409 no_active_playback', async () => {
    setup()
    await playing(EPISODE)
    await drive(stopPlayback())

    const res = await seek({ mode: 'relative_on_demand', delta_s: -180 })

    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_playback' } })
  })
})
