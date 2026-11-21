/**
 * Row H (resolver half) of openspec/changes/resolver-playback-pause-and-respawn-fixes
 * (decided 2026-09-29, Maz): the resolver keeps pause across every stream swap.
 * `playback` ADDED requirement "A stream swap keeps a paused session paused":
 * a swap `/seek` on a paused session (a rewind from the master onto the shim,
 * `live_edge` or a forward seek past the edge from the shim onto the master)
 * behaves like an in-stream seek — mpv moves to the target and stays paused —
 * and so do the end-of-stream retry on the shim and an automatic shim → live
 * swap that a /pause overtakes while it probes the master. For a paused session
 * `/seek` answers once the replacement has loaded, paused, at the target; a
 * `/unpause` sent straight after resumes the replacement in place, even if it
 * has not finished loading.
 *
 * "Paused" is judged on each fake mpv's own `pause` property (a live child
 * whose `pause` is not true would be audible once it loads) and on its output
 * being released (`--ao=null`, the state `/pause` leaves mpv in; `/unpause`
 * restores it), as row G does for the zone reroute.
 *
 * Public surface only (ADR 0001 step 1): the Player's exported functions and
 * the /seek route against the fake mpv; only the auto-swap's HEAD probe
 * (global fetch) is faked besides mpv and the timers.
 */
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, advance, advanceUntil, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  pausePlayback,
  unpausePlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerSeekRoute } from '../../../src/seekRoute.js'

// ── Fixtures ──────────────────────────────────────────────────────────────────

const STATION = 'bbc_radio_fourfm'
const UK_BASE = (process.env.RADIOBOX_LIVE_HLS_BASE_URL
  ?? process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks').replace(/\/$/, '')
const UK_MASTER_URL = `${UK_BASE}/${STATION}.m3u8`

/** Live radio on BBC's UK master URL, as /play builds it. */
const LIVE_UK: ContentRef = {
  url: UK_MASTER_URL,
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  cookieRequired: false,
  stationId: STATION,
}

const SHIM_DURATION_S = 21_600

const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

// ── The network boundary: the auto-swap's HEAD probe ─────────────────────────

let masterReachable = true

// ── Helpers ───────────────────────────────────────────────────────────────────

let app: FastifyInstance

function seek(body: Record<string, unknown>) {
  return drive(app.inject({ method: 'POST', url: '/seek', payload: body }))
}

async function subscribed(child: FakeMpvChild): Promise<void> {
  await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
  await flushIo()
}

/** Play live radio on the master URL; returns the playing master child. */
async function playingMaster(): Promise<FakeMpvChild> {
  await drive(startPlayback(LIVE_UK))
  const child = fakeMpv.latest()
  await subscribed(child)
  expect(getState().state).toBe('playing')
  return child
}

/** Rewind a playing master onto the shim (playing); returns the shim child. */
async function playingShim(positionS = 600): Promise<FakeMpvChild> {
  await playingMaster()
  const res = await seek({ mode: 'relative_back_from_live', position_s: positionS })
  expect(res.json()).toMatchObject({ ok: true, swapped: true })
  const shim = fakeMpv.latest()
  expect(isShim(shim)).toBe(true)
  await subscribed(shim)
  expect(getState().state).toBe('playing')
  return shim
}

/** /pause a playing stream; mpv's own pause property confirms it. */
async function pause(child: FakeMpvChild): Promise<void> {
  await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })
  expect(child.properties.pause).toBe(true)
  expect(audible()).toEqual([])
}

/** Live mpv children that would be audible once loaded (not paused), by spawn number. */
function audible(): number[] {
  return fakeMpv.children.flatMap((c, i) => (!c.exited && c.properties.pause !== true ? [i + 1] : []))
}

/**
 * The swap replaced `old` with one new mpv, spawned paused with its output
 * released (as /pause leaves mpv), on `url`.
 */
function replacedPaused(old: FakeMpvChild, url: (c: FakeMpvChild) => boolean): FakeMpvChild {
  expect(old.signals).toEqual(['SIGTERM'])
  const alive = fakeMpv.children.filter((c) => !c.exited)
  expect(alive).toHaveLength(1)
  const child = alive[0]
  expect(child).not.toBe(old)
  expect(url(child)).toBe(true)
  expect(child.properties.pause).toBe(true)
  expect(child.arg('--ao')).toBe('null')
  return child
}

/** /unpause resumes `paused` in place: output restored, unpaused, no new spawn. */
async function unpauseInPlace(paused: FakeMpvChild): Promise<void> {
  const spawned = fakeMpv.children.length
  await drive(unpausePlayback())
  await flushIo()
  expect(fakeMpv.children).toHaveLength(spawned)
  expect(paused.signals).toEqual([])
  expect(paused.properties.ao).toBe('alsa')
  expect(paused.properties.pause).toBe(false)
  expect(getState().state).toBe('playing')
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
  masterReachable = true
  vi.stubGlobal('fetch', vi.fn(async () => new Response(null, { status: masterReachable ? 200 : 503 })))
  fakeMpv.defaults({ autoPlay: true })
  fakeMpv.onSpawn((c) => {
    if (isShim(c)) c.setProperty('duration', SHIM_DURATION_S)
  })
}

// ── Swap seeks on a paused session ───────────────────────────────────────────

describe('a swap /seek on a paused session keeps it paused', () => {
  // spec: playback/a-paused-rewind-from-live-swaps-to-the-shim-and-stays-paused
  it('a rewind from the master: the shim is spawned paused, the seek answers once it has loaded paused at the target, and /unpause straight after resumes it in place', async () => {
    setup()
    const master = await playingMaster()
    await pause(master)
    // The shim loads only when the test says so.
    fakeMpv.defaults({ autoPlay: false })

    let answered = false
    const res = app.inject({ method: 'POST', url: '/seek', payload: { mode: 'relative_back_from_live', position_s: 600 } })
    void res.then(() => { answered = true })
    await advanceUntil(() => fakeMpv.children.length === 2)
    const shim = fakeMpv.latest()
    await subscribed(shim)
    await advance(1_000)
    // Spawned paused AND positioned at the target: mpv applies --start on load.
    expect(shim.hasArg('--pause')).toBe(true)
    expect(shim.arg('--start')).toBe('-600')
    expect(shim.sent('seek')).toEqual([])
    // Not answered while the replacement is still loading.
    expect(answered).toBe(false)
    expect(getState().state).toBe('loading')

    shim.play()
    const answer = await drive(res)
    expect(answer.statusCode).toBe(200)
    expect(answer.json()).toEqual({ ok: true, rewound_s: 600, swapped: true })
    expect(replacedPaused(master, isShim)).toBe(shim)
    expect(getState()).toMatchObject({ state: 'paused', stationId: STATION, title: 'BBC Radio 4' })

    // No audio while paused, and no stall recovery on a stream that cannot advance.
    await advance(30_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(2)
    expect(audible()).toEqual([])
    expect(getState().state).toBe('paused')

    await unpauseInPlace(shim)
    expect(shim.sent('seek')).toEqual([])
  })

  // spec: playback/back-to-live-from-a-paused-rewind-ends-playing
  // spec: playback/a-paused-back-to-live-swaps-to-the-master-url-and-stays-paused
  it('live_edge from the shim: the master is spawned paused, the seek answers once it has loaded paused, and /unpause resumes it at the live edge in place', async () => {
    setup()
    const shim = await playingShim()
    await pause(shim)
    fakeMpv.defaults({ autoPlay: false })

    let answered = false
    const res = app.inject({ method: 'POST', url: '/seek', payload: { mode: 'live_edge' } })
    void res.then(() => { answered = true })
    await advanceUntil(() => fakeMpv.children.length === 3)
    const loading = fakeMpv.latest()
    await subscribed(loading)
    await advance(1_000)
    expect(answered).toBe(false)
    expect(getState().state).toBe('loading')

    loading.play()
    const answer = await drive(res)
    expect(answer.json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    const master = replacedPaused(shim, (c) => c.url === UK_MASTER_URL)
    expect(master).toBe(loading)
    expect(master.hasArg('--start')).toBe(false)
    expect(getState()).toMatchObject({ state: 'paused', stationId: STATION })
    await advance(30_000, { stepMs: 500 })
    expect(audible()).toEqual([])
    expect(fakeMpv.children).toHaveLength(3)

    await unpauseInPlace(master)
  })

  it('forward past the edge (relative_within_buffer) from the shim: swapped_to_live, the master paused; /unpause resumes it in place', async () => {
    setup()
    const shim = await playingShim()
    shim.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: 0, end: SHIM_DURATION_S }] })
    shim.setProperty('time-pos', SHIM_DURATION_S - 20)
    await pause(shim)

    const res = await seek({ mode: 'relative_within_buffer', delta_s: 60 })

    expect(res.json()).toEqual({ ok: true, status: 'swapped_to_live' })
    const master = replacedPaused(shim, (c) => c.url === UK_MASTER_URL)
    expect(getState().state).toBe('paused')

    await unpauseInPlace(master)
  })

  it('an /unpause straight after a paused swap whose replacement has not loaded yet resumes it once it loads', async () => {
    setup()
    const shim = await playingShim()
    await pause(shim)
    // The master never loads within the seek's wait.
    fakeMpv.defaults({ autoPlay: false })

    const res = await seek({ mode: 'live_edge' })

    expect(res.json()).toEqual({ ok: true, swapped: true, mode: 'live_edge' })
    const master = replacedPaused(shim, (c) => c.url === UK_MASTER_URL)
    expect(getState().state).toBe('loading')

    await drive(unpausePlayback())
    master.play()
    await flushIo()

    expect(fakeMpv.children).toHaveLength(3)
    expect(master.properties.ao).toBe('alsa')
    expect(master.properties.pause).toBe(false)
    expect(audible()).toEqual([3])
    expect(getState().state).toBe('playing')
  })
})

// ── The automatic shim → live swap ───────────────────────────────────────────

describe('the automatic shim → live swap', () => {
  it('a /pause that lands while the auto-swap probes the master: the swap spawns the master paused', async () => {
    setup()
    const shim = await playingShim()
    let answerProbe!: (r: Response) => void
    vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>((resolve) => { answerProbe = resolve })))
    shim.emitProperty('playback-time', SHIM_DURATION_S - 30)
    await advance(100)
    expect(fakeMpv.children).toHaveLength(2)
    await pause(shim)

    answerProbe(new Response(null, { status: 200 }))
    await advance(2_000)
    await flushIo()

    const master = replacedPaused(shim, (c) => c.url === UK_MASTER_URL)
    expect(getState().state).toBe('paused')

    await unpauseInPlace(master)
  })
})

// ── The end-of-stream retry on a paused shim ─────────────────────────────────

describe('the EOF retry on a paused shim keeps it paused', () => {
  // spec: playback/the-end-of-stream-retry-on-a-paused-shim-keeps-it-paused
  it('an eof-reached near the snapshot edge while paused swaps to the master paused; /unpause resumes it in place', async () => {
    setup()
    const shim = await playingShim()
    // Near the edge with the master unreachable: the auto-swap aborts and the
    // shim keeps playing, as before an EOF retry.
    masterReachable = false
    shim.emitProperty('playback-time', SHIM_DURATION_S - 10)
    await advance(100)
    expect(fakeMpv.children).toHaveLength(2)
    await pause(shim)

    shim.emitProperty('eof-reached', true)
    await advance(2_000)
    await flushIo()

    const master = replacedPaused(shim, (c) => c.url === UK_MASTER_URL)
    expect(getState()).toMatchObject({ state: 'paused', stationId: STATION })
    await advance(30_000, { stepMs: 500 })
    expect(audible()).toEqual([])
    expect(fakeMpv.children).toHaveLength(3)

    await unpauseInPlace(master)
  })
})
