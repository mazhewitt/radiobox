/**
 * Row A of openspec/changes/resolver-playback-pause-and-respawn-fixes
 * (.scratch/bbc-live-stall-recovery/04): a `/pause` that arrives while a
 * backoff respawn is booked takes effect. `live-radio` ADDED requirement "A
 * paused live-radio session stays silent through stall recovery", scenario
 * "A wake during a booked backoff respawn pauses it".
 *
 * Decided (task 1.2, option 1): the pause holds the booking (no mpv is
 * spawned while paused) and `/unpause` re-books it at its original due time,
 * or at once when that has passed. The episode ledger already recorded the
 * booked attempt (its `consecutive` and its time), so firing at the due time
 * keeps the ledger truthful.
 *
 * Public surface only (ADR 0001 step 1): the Player's exported functions
 * against the fake mpv; no test seams, no resolver module mocked.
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
  pausePlayback,
  unpausePlayback,
  restorePlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerSeekRoute } from '../../../src/seekRoute.js'

const LIVE: ContentRef = {
  url: 'https://media.example.invalid/hls/uk/bbc_radio_fourfm.m3u8',
  title: 'Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
  cookieRequired: false,
}

const TEN_MINUTES_MS = 600_000

// ── Span capture (serialised stderr JSON lines, as the log shipper reads them) ──

let stderrLines: string[] = []

interface Span {
  stage: string
  t_start_unix_ns: number
  attrs: Record<string, unknown>
}

function spans(stage: string): Span[] {
  const out: Span[] = []
  for (const line of stderrLines) {
    try {
      const o = JSON.parse(line)
      if (o && o.stage === stage) out.push(o as Span)
    } catch { /* not a span */ }
  }
  return out
}

function respawns(): Span[] {
  return spans('resolver.mpv.respawn').filter((s) => s.attrs.reason !== 'playback_stalled_repeatedly')
}

function giveUps(): Span[] {
  return spans('resolver.mpv.respawn').filter((s) => s.attrs.reason === 'playback_stalled_repeatedly')
}

const startMs = (s: Span): number => Math.round(s.t_start_unix_ns / 1_000_000)

// ── Driving helpers ─────────────────────────────────────────────────────────

async function playPlaying(ref: ContentRef): Promise<FakeMpvChild> {
  await drive(startPlayback(ref))
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

/**
 * /play live radio and stall until the watchdog respawns (the episode opens);
 * returns the respawned (second) mpv, playing.
 */
async function firstRespawn(): Promise<{ second: FakeMpvChild; stallAt: number }> {
  const first = await playPlaying(LIVE)
  for (let i = 0; i < 3; i++) {
    first.tickPlaybackTime(1)
    await advance(1_000, { stepMs: 100 })
  }
  await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 10_000 })
  await flushIo()
  expect(fakeMpv.children).toHaveLength(2)
  return { second: fakeMpv.latest(), stallAt: startMs(respawns()[0]) }
}

/**
 * As firstRespawn, then the respawned mpv exits: a backoff respawn is booked
 * for 5 s after the first one and `/state` is `loading`.
 */
async function bookedAfterExit(): Promise<{ stallAt: number }> {
  const { second, stallAt } = await firstRespawn()
  second.exit(2)
  await flushIo()
  expect(getState().state).toBe('loading')
  return { stallAt }
}

let app: FastifyInstance

function seek(body: Record<string, unknown>) {
  return drive(app.inject({ method: 'POST', url: '/seek', payload: body }))
}

const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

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

beforeEach(() => {
  stderrLines = []
  vi.spyOn(process.stderr, 'write').mockImplementation((chunk: string | Uint8Array) => {
    stderrLines.push(...String(chunk).split('\n').filter((l) => l.length > 0))
    return true
  })
})

afterEach(async () => {
  await drive(stopPlayback())
  await drive(restorePlayback())
  vi.useRealTimers()
  vi.restoreAllMocks()
  fakeMpv.reset()
})

describe('row A: /pause while a backoff respawn is booked', () => {
  // spec: live-radio/a-wake-during-a-booked-backoff-respawn-pauses-it
  it('reports paused, starts no mpv past the booking, and /unpause resumes the same station with the episode kept', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    await bookedAfterExit()

    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused', title: 'Radio 4' })
    expect(getState()).toMatchObject({ state: 'paused', title: 'Radio 4', stationId: 'bbc_radio_fourfm' })

    // Well past the booked 5 s step: no mpv runs while paused.
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(2)
    expect(respawns()).toHaveLength(1)
    expect(getState().state).toBe('paused')
    // A second wake's /pause still reports paused.
    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })

    // The booking's due time has passed: /unpause respawns at once.
    const unpausedAt = Date.now()
    await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'loading', title: 'Radio 4' })
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(startMs(respawns()[1]) - unpausedAt).toBeLessThan(500)
    expect(respawns()[1].attrs).toMatchObject({ reason: 'exited', consecutive: 2 })
    expect(fakeMpv.children).toHaveLength(3)
    expect(fakeMpv.latest().url).toBe(LIVE.url)
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4', stationId: 'bbc_radio_fourfm' })

    // The next failure waits the next backoff step after the respawn that
    // actually ran, not after the booking's original due time.
    fakeMpv.latest().exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')
    await advanceUntil(() => respawns().length === 3, { stepMs: 100, maxMs: 20_000 })
    expect(startMs(respawns()[2]) - startMs(respawns()[1])).toBe(10_000)
    expect(respawns()[2].attrs).toMatchObject({ reason: 'exited', consecutive: 3 })
  })

  it('an /unpause inside the backoff step respawns at the booked time, not earlier', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { stallAt } = await bookedAfterExit()

    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })
    await advance(stallAt + 2_000 - Date.now(), { stepMs: 100 })
    await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'loading' })
    expect(fakeMpv.children).toHaveLength(2)

    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(startMs(respawns()[1]) - stallAt).toBe(5_000)
    expect(respawns()[1].attrs).toMatchObject({ reason: 'exited', consecutive: 2 })
    expect(getState().state).toBe('playing')
  })

  // spec: live-radio/a-pause-suspends-retrying-without-resetting-the-episode
  // spec: live-radio/a-wake-during-a-booked-backoff-respawn-pauses-it
  it("keeps the 10-minute ceiling: after pause and unpause the give-up still comes 10 minutes after the episode's first stall", async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { stallAt } = await bookedAfterExit()

    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })
    await advance(60_000, { stepMs: 500 })
    await drive(unpausePlayback())
    await advanceUntil(() => fakeMpv.children.length === 3, { stepMs: 100, maxMs: 10_000 })
    await flushIo()

    while (getState().state !== 'error') {
      const before = fakeMpv.children.length
      fakeMpv.latest().exit(2)
      await flushIo()
      if (getState().state === 'error') break
      expect(getState().state).toBe('loading')
      await advanceUntil(() => fakeMpv.children.length > before, { stepMs: 500, maxMs: 40_000 })
      await flushIo()
    }
    const gaveUpAt = Date.now()
    expect(gaveUpAt - stallAt).toBeGreaterThanOrEqual(TEN_MINUTES_MS)
    expect(gaveUpAt - stallAt).toBeLessThan(TEN_MINUTES_MS + 30_000)
    expect(giveUps()).toHaveLength(1)
    expect(respawns().map((s) => s.attrs.consecutive)).toEqual(respawns().map((_, i) => i + 1))
  })

  it('/stop while paused cancels the held booking: a later /unpause starts nothing', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    await bookedAfterExit()
    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })

    await expect(drive(stopPlayback())).resolves.toMatchObject({ state: 'idle' })
    // No session is left: /state does not keep reporting `paused` (the
    // orchestrator treats `paused` as a live session and warm-resumes it).
    expect(getState().state).toBe('idle')
    // The held booking is gone: the end-of-listen /unpause finds nothing to resume.
    await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'idle' })
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(2)
    expect(respawns()).toHaveLength(1)
    expect(getState().state).toBe('idle')
  })

  it('a fresh /play while paused cancels the held booking: a later /unpause does not respawn it', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    await bookedAfterExit()
    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })

    const third = await playPlaying(LIVE)
    await drive(unpausePlayback())
    // Keep the new stream healthy so no fresh stall muddies the count.
    for (let i = 0; i < 30; i++) {
      third.tickPlaybackTime(1)
      await advance(1_000, { stepMs: 100 })
    }
    expect(fakeMpv.children).toHaveLength(3)
    expect(third.signals).toEqual([])
    expect(respawns()).toHaveLength(1)
    expect(getState().state).toBe('playing')
  })

  it('an mpv exit after an end of stream, while the booking is held, books nothing more: no audio starts while paused', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second } = await firstRespawn()
    // mpv runs with --idle=once: the end of stream books the respawn, and the
    // old mpv exits afterwards. The /pause lands in between.
    second.emitProperty('eof-reached', true)
    await flushIo()
    expect(getState().state).toBe('loading')
    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })

    second.exit(0)
    await flushIo()
    expect(getState().state).toBe('paused')
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(2)
    expect(respawns()).toHaveLength(1)
    expect(getState().state).toBe('paused')

    await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'loading' })
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(fakeMpv.children).toHaveLength(3)
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })
  })

  it('a rewind seek while the booking is held drops it: the end-of-listen /unpause keeps the rewound stream playing and stall recovery stays armed', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', 21_600)
    })
    await bookedAfterExit()
    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })

    const res = await seek({ mode: 'relative_back_from_live', position_s: 600 })
    expect(res.statusCode).toBe(200)
    const shim = fakeMpv.latest()
    expect(isShim(shim)).toBe(true)
    await flushIo()

    await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'playing' })
    // A healthy rewound stream: the dropped booking does not replace it.
    for (let i = 0; i < 20; i++) {
      shim.tickPlaybackTime(1)
      await advance(1_000, { stepMs: 100 })
    }
    expect(shim.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(3)
    expect(getState().state).toBe('playing')

    // Then it stalls (no playback-time progress): the watchdog is armed and
    // respawns it.
    await advanceUntil(() => fakeMpv.children.length === 4, { stepMs: 500, maxMs: 60_000 })
    await flushIo()
    expect(isShim(fakeMpv.latest())).toBe(true)
    expect(getState().state).toBe('playing')
  })

  it('a rewind seek while the booking is held drops it: the rewound mpv exiting is not swallowed', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', 21_600)
    })
    await bookedAfterExit()
    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })
    const res = await seek({ mode: 'relative_back_from_live', position_s: 600 })
    expect(res.statusCode).toBe(200)
    const shim = fakeMpv.latest()
    expect(isShim(shim)).toBe(true)
    await flushIo()

    shim.exit(2)
    await flushIo()
    await advance(60_000, { stepMs: 500 })
    // Not a phantom `playing` with no mpv behind it.
    expect(getState().state).not.toBe('playing')
  })
})
