/**
 * Row C of openspec/changes/resolver-playback-pause-and-respawn-fixes: a duck
 * survives the resolver replacing mpv. `audio-duck-on-wake` ADDED requirement
 * "A duck survives the resolver replacing mpv", scenario "A stall respawn
 * during a timer chime stays quiet".
 *
 * The duck bookkeeping (volume.ts) is process-scoped, but a replacement mpv
 * used to start at mpv's default volume (100 %), so a respawn or a stream swap
 * during a chime brought playback back at full volume under the chime. The
 * replacement now starts at the ducked level; `/volume/restore` still ends the
 * duck, on whichever mpv is running then. A fresh `/play` is not a
 * replacement: it (and `/stop`) ends the duck, so the new stream starts at the
 * default level.
 *
 * Public surface only (ADR 0001 step 1): the Player's exported functions, the
 * volume and seek routes, against the fake mpv; only process, timer and the
 * auto-swap probe's network boundaries are faked. Audio-out `alsa` with no
 * zone wiring: content is on the default `kitchen` zone, where a duck applies.
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, advance, advanceUntil, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  restorePlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerSeekRoute } from '../../../src/seekRoute.js'
import { registerVolumeRoutes } from '../../../src/volumeRoutes.js'

const LIVE: ContentRef = {
  url: 'https://media.example.invalid/hls/uk/bbc_radio_fourfm.m3u8',
  title: 'Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
  cookieRequired: false,
}

// Live radio on BBC's UK master URL, as /play builds it, so a rewind /seek
// swaps it onto the live shim.
const UK_BASE = (process.env.RADIOBOX_LIVE_HLS_BASE_URL
  ?? process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks').replace(/\/$/, '')
const LIVE_UK: ContentRef = { ...LIVE, url: `${UK_BASE}/bbc_radio_fourfm.m3u8` }
const OTHER: ContentRef = {
  url: 'https://media.example.invalid/hls/uk/bbc_radio_two.m3u8',
  title: 'Radio 2',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_two',
  cookieRequired: false,
}
const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

let app: FastifyInstance

async function post(url: string, payload?: Record<string, unknown>) {
  const res = await drive(app.inject({ method: 'POST', url, ...(payload === undefined ? {} : { payload }) }))
  return { status: res.statusCode, body: res.json() }
}

/** The `set_property volume` values `child` received, in order. */
function volumeSets(child: FakeMpvChild): unknown[] {
  return child.sent('set_property').filter((c) => c[1] === 'volume').map((c) => c[2])
}

// ── Span capture (serialised stderr JSON lines, as the log shipper reads them) ──

let stderrLines: string[] = []

function respawnCount(): number {
  let n = 0
  for (const line of stderrLines) {
    try {
      const o = JSON.parse(line)
      if (o && o.stage === 'resolver.mpv.respawn' && o.attrs?.reason !== 'playback_stalled_repeatedly') n++
    } catch { /* not a span */ }
  }
  return n
}

// ── Driving helpers ─────────────────────────────────────────────────────────

async function playPlaying(ref: ContentRef): Promise<FakeMpvChild> {
  await drive(startPlayback(ref))
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

/** Stall `child` (three ticks, then frozen) until the watchdog's `count`-th respawn has spawned. */
async function stallUntilRespawn(child: FakeMpvChild, count: number): Promise<FakeMpvChild> {
  for (let i = 0; i < 3; i++) {
    child.tickPlaybackTime(1)
    await advance(1_000, { stepMs: 100 })
  }
  await advanceUntil(() => respawnCount() === count, { stepMs: 100, maxMs: 10_000 })
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

/** A timer chime's duck: -20 dB, 100 → 10, applied on the kitchen zone. */
async function chimeDuck(child: FakeMpvChild): Promise<void> {
  expect(await post('/volume/duck', { delta_db: 20 })).toEqual({
    status: 200,
    body: { ducked: true, previous_volume_percent: 100, current_volume_percent: 10, delta_db: 20 },
  })
  expect(child.properties.volume).toBe(10)
}

/** The chime ends: `/volume/restore` returns the running mpv to the pre-duck level. */
async function chimeEnds(child: FakeMpvChild): Promise<void> {
  expect(await post('/volume/restore')).toEqual({ status: 200, body: { restored: true, current_volume_percent: 100 } })
  expect(volumeSets(child)).toEqual([100])
  expect(child.properties.volume).toBe(100)
}

beforeAll(async () => {
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
  app = Fastify()
  registerSeekRoute(app)
  registerVolumeRoutes(app)
  await app.ready()
})

afterAll(async () => {
  await app.close()
})

beforeEach(() => {
  stderrLines = []
  vi.spyOn(process.stderr, 'write').mockImplementation((chunk: string | Uint8Array) => {
    stderrLines.push(...String(chunk).split('\n').filter((l) => l.length > 0))
    return true
  })
})

afterEach(async () => {
  await drive(stopPlayback())
  // Clears any duck a test left behind (mpv is gone by now).
  await drive(restorePlayback())
  vi.useRealTimers()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
  fakeMpv.reset()
})

describe('row C: a duck survives the resolver replacing mpv', () => {
  // spec: audio-duck-on-wake/a-stall-respawn-during-a-timer-chime-stays-quiet
  it('a stall respawn during a timer chime starts at the ducked level; /volume/restore returns it to the pre-duck level', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true })
    const first = await playPlaying(LIVE)
    await chimeDuck(first)

    const second = await stallUntilRespawn(first, 1)

    expect(fakeMpv.children).toHaveLength(2)
    expect(second.url).toBe(LIVE.url)
    expect(second.properties.volume).toBe(10)
    expect(second.arg('--volume')).toBe('10')
    // Nothing brought it up to full volume under the chime.
    expect(volumeSets(second)).toEqual([])

    await chimeEnds(second)
  })

  it('a booked backoff respawn during a chime starts at the ducked level too', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)
    const second = await stallUntilRespawn(first, 1)
    await chimeDuck(second)

    // Inside the stall episode an exit books the next backoff respawn.
    second.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')
    await advanceUntil(() => respawnCount() === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()

    const third = fakeMpv.latest()
    expect(fakeMpv.children).toHaveLength(3)
    expect(third.properties.volume).toBe(10)
    expect(third.arg('--volume')).toBe('10')
    expect(getState().state).toBe('playing')

    await chimeEnds(third)
  })

  it('a swap /seek during a chime (rewind onto the shim, then back to live) keeps the ducked level on each replacement', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true })
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', 21_600)
    })
    const master = await playPlaying(LIVE_UK)
    await chimeDuck(master)

    expect((await post('/seek', { mode: 'relative_back_from_live', position_s: 600 })).status).toBe(200)
    await flushIo()
    const shim = fakeMpv.latest()
    expect(isShim(shim)).toBe(true)
    expect(shim.properties.volume).toBe(10)
    expect(shim.arg('--volume')).toBe('10')

    expect(await post('/seek', { mode: 'live_edge' })).toEqual({
      status: 200,
      body: { ok: true, swapped: true, mode: 'live_edge' },
    })
    await flushIo()
    const back = fakeMpv.latest()
    expect(back.url).toBe(LIVE_UK.url)
    expect(back.properties.volume).toBe(10)
    expect(back.arg('--volume')).toBe('10')
    expect(getState().state).toBe('playing')

    await chimeEnds(back)
  })

  it('the automatic shim → live swap during a chime starts the master at the ducked level', async () => {
    useFakeClock()
    vi.stubGlobal('fetch', vi.fn(async () => new Response(null, { status: 200 })))
    fakeMpv.defaults({ autoPlay: true })
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', 5400)
    })
    await playPlaying(LIVE_UK)
    expect((await post('/seek', { mode: 'relative_back_from_live', position_s: 600 })).status).toBe(200)
    await flushIo()
    const shim = fakeMpv.latest()
    expect(isShim(shim)).toBe(true)
    await chimeDuck(shim)

    // Near the snapshot edge: the resolver swaps the shim for the master.
    shim.emitProperty('playback-time', 5400 - 30)
    await advance(2000)

    expect(fakeMpv.children).toHaveLength(3)
    const master = fakeMpv.latest()
    expect(master.url).toBe(LIVE_UK.url)
    expect(master.properties.volume).toBe(10)
    expect(master.arg('--volume')).toBe('10')

    await chimeEnds(master)
  })

  it('after the chime ends, a later replacement starts at the default level again', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true })
    const first = await playPlaying(LIVE)
    await chimeDuck(first)
    expect(await post('/volume/restore')).toEqual({ status: 200, body: { restored: true, current_volume_percent: 100 } })

    const second = await stallUntilRespawn(first, 1)
    expect(second.arg('--volume')).toBeUndefined()
    expect(second.properties.volume).toBe(100)
  })

  it('a /volume/restore while the replacement is still booked ends the duck: the respawn starts at the default level', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)
    const second = await stallUntilRespawn(first, 1)
    await chimeDuck(second)

    second.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')
    // The chime ends with no mpv running: the duck is over.
    expect(await post('/volume/restore')).toEqual({
      status: 200,
      body: { restored: false, current_volume_percent: 100, reason: 'mpv_not_running' },
    })

    await advanceUntil(() => respawnCount() === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    const third = fakeMpv.latest()
    expect(fakeMpv.children).toHaveLength(3)
    expect(third.arg('--volume')).toBeUndefined()
    expect(third.properties.volume).toBe(100)
  })
})

// A fresh `/play` is not a replacement (delta: "A fresh `/play` is not a
// replacement and is out of scope"): it ends the duck bookkeeping, so a
// chime whose `/volume/restore` was lost cannot leave every later stream
// ducked, and a fresh `/play` stays the voice recovery from a lost restore
// (orchestrator chime.rs: "recoverable via voice command").
describe('row C: a fresh /play is not a replacement', () => {
  it('a lost /volume/restore does not outlive the stream: /stop, then a fresh /play starts at the default level, and so does its own respawn', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true })
    const first = await playPlaying(LIVE)
    await chimeDuck(first)
    // The chime's restore never arrives.
    await drive(stopPlayback())

    const fresh = await playPlaying(OTHER)
    expect(fresh.url).toBe(OTHER.url)
    expect(fresh.arg('--volume')).toBeUndefined()
    expect(fresh.properties.volume).toBe(100)

    // A replacement of the fresh stream is not ducked either.
    const respawned = await stallUntilRespawn(fresh, 1)
    expect(respawned.url).toBe(OTHER.url)
    expect(respawned.arg('--volume')).toBeUndefined()
    expect(respawned.properties.volume).toBe(100)

    // The next chime ducks from full volume and restores to it.
    await chimeDuck(respawned)
    expect(await post('/volume/restore')).toEqual({ status: 200, body: { restored: true, current_volume_percent: 100 } })
    expect(volumeSets(respawned)).toEqual([10, 100])
  })

  it('a fresh /play during a duck (no /stop) starts at the default level, and the late restore changes nothing', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true })
    const first = await playPlaying(LIVE)
    await chimeDuck(first)

    const fresh = await playPlaying(OTHER)
    expect(fresh.arg('--volume')).toBeUndefined()
    expect(fresh.properties.volume).toBe(100)

    expect(await post('/volume/restore')).toEqual({
      status: 200,
      body: { restored: false, current_volume_percent: 100, reason: 'no_prior_duck' },
    })
    expect(volumeSets(fresh)).toEqual([])
    expect(fresh.properties.volume).toBe(100)
  })

  it('/stop ends the duck: with nothing playing the volume peer reports the pre-duck level, not the ducked one', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true })
    const first = await playPlaying(LIVE)
    await chimeDuck(first)
    await drive(stopPlayback())

    expect(await post('/volume/duck', { delta_db: 20 })).toEqual({
      status: 200,
      body: { ducked: false, previous_volume_percent: 100, current_volume_percent: 100, delta_db: 20, reason: 'mpv_not_running' },
    })
    expect(await post('/volume/restore')).toEqual({
      status: 200,
      body: { restored: false, current_volume_percent: 100, reason: 'no_prior_duck' },
    })
  })
})
