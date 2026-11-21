/**
 * Row B of openspec/changes/resolver-playback-pause-and-respawn-fixes
 * (finding c1 of .scratch/architecture-debt-survey/07): a terminal event
 * (mpv exit, `idle-active=true`, `eof-reached`) while the stream is paused
 * inside an open stall episode does not restart audio. `live-radio` ADDED
 * requirement "A paused live-radio session stays silent through stall
 * recovery", scenario "mpv exits or ends while paused inside a stall episode".
 *
 * Decided (task 2.2): the failed attempt is still recorded on the episode
 * (its `consecutive` and its backoff step), but the booked respawn is held
 * as row A's `/pause` holds one, so no mpv spawns while paused and `/unpause`
 * re-books it. The pause intent (row A) is what says "paused"; its clear
 * points (`/unpause`, a fresh `/play`) are pinned here too.
 *
 * Decided (verification retry): the hold applies past the 10-minute ceiling
 * too, as for a paused playing stream; the give-up comes at the first failure
 * after `/unpause`. And it applies only while the session IS paused, not on
 * the intent alone: a stale intent does not hold recovery. A swap `/seek` used
 * to start the paused session playing with the intent still set (since row H
 * it keeps the pause); a stall respawn queued behind a `/pause` still does.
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

// Live radio on BBC's UK master URL, as /play builds it, so a rewind /seek
// swaps it onto the live shim.
const UK_BASE = (process.env.RADIOBOX_LIVE_HLS_BASE_URL
  ?? process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks').replace(/\/$/, '')
const LIVE_UK: ContentRef = { ...LIVE, url: `${UK_BASE}/bbc_radio_fourfm.m3u8` }
const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

let app: FastifyInstance

function seek(body: Record<string, unknown>) {
  return drive(app.inject({ method: 'POST', url: '/seek', payload: body }))
}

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

/** Stall `child` (three ticks, then frozen) until the watchdog respawns it. */
async function stallUntilRespawn(child: FakeMpvChild, count: number): Promise<FakeMpvChild> {
  for (let i = 0; i < 3; i++) {
    child.tickPlaybackTime(1)
    await advance(1_000, { stepMs: 100 })
  }
  await advanceUntil(() => respawns().length === count, { stepMs: 100, maxMs: 10_000 })
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

/**
 * /play live radio and stall until the watchdog respawns (the episode opens);
 * the respawned (second) mpv reaches `playing` with no playback progress, so
 * the episode stays open. Then /pause it.
 */
async function pausedInsideEpisode(): Promise<{ second: FakeMpvChild; stallAt: number }> {
  const first = await playPlaying(LIVE)
  const second = await stallUntilRespawn(first, 1)
  expect(fakeMpv.children).toHaveLength(2)
  await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused', title: 'Radio 4' })
  expect(second.properties.pause).toBe(true)
  return { second, stallAt: startMs(respawns()[0]) }
}

/**
 * A stale pause intent: /play live radio, let it stall, and /pause it while
 * the watchdog decides the stall respawn (the pause's IPC is held, so the
 * respawn queues behind it). The respawn then runs after the pause and, today,
 * spawns the replacement playing: the pause intent is still set, but the
 * session is not paused. Not decided behaviour, only the driver the guards
 * need; revisit this if a stall respawn ever reads the pause intent.
 */
async function staleIntentAfterQueuedStallRespawn(): Promise<FakeMpvChild> {
  const first = await playPlaying(LIVE)
  for (let i = 0; i < 2; i++) {
    first.tickPlaybackTime(1)
    await advance(1_000, { stepMs: 100 })
  }
  first.tickPlaybackTime(1)
  const lastAdvanceAt = Date.now()
  await advance(5_600, { stepMs: 100 })
  expect(respawns()).toHaveLength(0)

  // The stall tick lands between +6.0 s and +6.5 s; the pause's IPC timeout at +6.6 s.
  const held = first.hold(['set_property', 'pause'])
  const pause = pausePlayback()
  await held.received
  await advance(lastAdvanceAt + 6_550 - Date.now(), { stepMs: 50 })
  expect(first.signals).toEqual([])
  held.release()
  await expect(drive(pause)).resolves.toMatchObject({ state: 'paused' })

  await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 5_000 })
  await flushIo()
  expect(respawns()[0].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
  expect(first.signals).toEqual(['SIGTERM'])
  const second = fakeMpv.latest()
  expect(fakeMpv.children).toHaveLength(2)
  expect(second.properties.pause).toBe(false)
  expect(getState().state).toBe('playing')
  return second
}

type Terminal = 'exit' | 'idle-active' | 'eof-reached'

function fireTerminal(child: FakeMpvChild, kind: Terminal): void {
  if (kind === 'exit') child.exit(2)
  else child.emitProperty(kind, true)
}

const REASON: Record<Terminal, string> = { exit: 'exited', 'idle-active': 'ended', 'eof-reached': 'ended' }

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

describe('row B: a terminal event while paused inside an open stall episode', () => {
  // spec: live-radio/mpv-exits-or-ends-while-paused-inside-a-stall-episode
  it.each<Terminal>(['exit', 'idle-active', 'eof-reached'])(
    '%s while paused starts no mpv and keeps /state paused; /unpause respawns the same station with the episode kept',
    async (kind) => {
      useFakeClock()
      fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
      const { second } = await pausedInsideEpisode()

      fireTerminal(second, kind)
      await flushIo()
      expect(getState()).toMatchObject({ state: 'paused', title: 'Radio 4', stationId: 'bbc_radio_fourfm' })

      // Well past the next backoff step: no mpv runs while paused.
      await advance(60_000, { stepMs: 500 })
      expect(fakeMpv.children).toHaveLength(2)
      expect(respawns()).toHaveLength(1)
      expect(getState().state).toBe('paused')
      // A second wake's /pause still reports paused.
      await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })

      await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'loading', title: 'Radio 4' })
      await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
      await flushIo()
      // The failed attempt counted: this is the episode's second respawn.
      expect(respawns()[1].attrs).toMatchObject({ reason: REASON[kind], consecutive: 2 })
      expect(fakeMpv.children).toHaveLength(3)
      expect(fakeMpv.latest().url).toBe(LIVE.url)
      expect(fakeMpv.latest().properties.pause).toBe(false)
      expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4', stationId: 'bbc_radio_fourfm' })
    },
  )

  it.each<Terminal>(['exit', 'idle-active', 'eof-reached'])(
    '%s while paused past the 10-minute ceiling keeps /state paused; /unpause respawns, and the give-up comes at the next failure',
    async (kind) => {
      useFakeClock()
      fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
      const { second, stallAt } = await pausedInsideEpisode()

      // A long pause: the episode's ceiling passes while paused.
      await advance(TEN_MINUTES_MS + 60_000, { stepMs: 5_000 })
      expect(Date.now() - stallAt).toBeGreaterThan(TEN_MINUTES_MS)
      expect(getState().state).toBe('paused')

      fireTerminal(second, kind)
      await flushIo()
      expect(getState()).toMatchObject({ state: 'paused', title: 'Radio 4', stationId: 'bbc_radio_fourfm' })
      expect(giveUps()).toHaveLength(0)
      await advance(60_000, { stepMs: 500 })
      expect(fakeMpv.children).toHaveLength(2)
      expect(getState().state).toBe('paused')

      await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'loading', title: 'Radio 4' })
      await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
      await flushIo()
      expect(respawns()[1].attrs).toMatchObject({ reason: REASON[kind], consecutive: 2 })
      expect(fakeMpv.children).toHaveLength(3)
      expect(fakeMpv.latest().url).toBe(LIVE.url)
      expect(fakeMpv.latest().properties.pause).toBe(false)
      expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })

      // The ceiling was kept: the first failure after /unpause gives up.
      fakeMpv.latest().exit(2)
      await flushIo()
      expect(getState().state).toBe('error')
      expect(getState().error?.message).toMatch(/^Watchdog: playback_stalled_repeatedly /)
      expect(giveUps()).toHaveLength(1)
      await advance(60_000, { stepMs: 500 })
      expect(fakeMpv.children).toHaveLength(3)
    },
  )

  it('a swap /seek keeps the paused session paused (row H), and after /unpause an exit in the new stream\'s stall episode respawns and plays', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', 21_600)
    })
    await playPlaying(LIVE_UK)
    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })

    // Row H: a swap seek keeps the pause, so the intent is not stale; the
    // /unpause that follows clears it.
    const res = await seek({ mode: 'relative_back_from_live', position_s: 600 })
    expect(res.statusCode).toBe(200)
    await flushIo()
    const shim = fakeMpv.latest()
    expect(isShim(shim)).toBe(true)
    expect(shim.properties.pause).toBe(true)
    expect(getState().state).toBe('paused')
    await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'playing' })
    expect(shim.properties.pause).toBe(false)

    const respawned = await stallUntilRespawn(shim, 1)
    respawned.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(respawns()[1].attrs).toMatchObject({ reason: 'exited', consecutive: 2 })
    expect(fakeMpv.latest().properties.pause).toBe(false)
    expect(getState().state).toBe('playing')
  })

  it('a stale pause intent does not hold recovery: after a stall respawn queued behind a /pause started the session playing, an exit in its stall episode respawns and plays', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const second = await staleIntentAfterQueuedStallRespawn()

    second.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(respawns()[1].attrs).toMatchObject({ reason: 'exited', consecutive: 2 })
    expect(fakeMpv.children).toHaveLength(3)
    expect(fakeMpv.latest().properties.pause).toBe(false)
    expect(getState().state).toBe('playing')
  })

  it('a duplicate exit after an end of stream while paused books nothing more', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second } = await pausedInsideEpisode()

    // mpv runs with --idle=once: the end of stream, then the process exit.
    second.emitProperty('eof-reached', true)
    await flushIo()
    second.exit(0)
    await flushIo()
    expect(getState().state).toBe('paused')
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(2)

    await drive(unpausePlayback())
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    // Keep the respawned stream healthy so only a second booking could respawn it.
    const third = fakeMpv.latest()
    for (let i = 0; i < 30; i++) {
      third.tickPlaybackTime(1)
      await advance(1_000, { stepMs: 100 })
    }
    expect(third.signals).toEqual([])
    expect(respawns()).toHaveLength(2)
    expect(respawns()[1].attrs).toMatchObject({ consecutive: 2 })
    expect(fakeMpv.children).toHaveLength(3)
  })

  it("keeps the 10-minute ceiling: the give-up still comes 10 minutes after the episode's first stall", async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second, stallAt } = await pausedInsideEpisode()
    fireTerminal(second, 'exit')
    await flushIo()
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

  it('/unpause ends the pause: a later exit in the same episode books a respawn that plays', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second } = await pausedInsideEpisode()
    await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'playing' })

    second.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(respawns()[1].attrs).toMatchObject({ reason: 'exited', consecutive: 2 })
    expect(fakeMpv.children).toHaveLength(3)
    expect(getState().state).toBe('playing')
  })

  it('a fresh /play ends the pause: an exit inside its own stall episode books a respawn that plays', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    await pausedInsideEpisode()

    // No /unpause: the fresh /play alone ends the pause (and the episode).
    const third = await playPlaying(LIVE)
    const fourth = await stallUntilRespawn(third, 2)
    expect(respawns()[1].attrs).toMatchObject({ consecutive: 1 })

    fourth.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')
    await advanceUntil(() => respawns().length === 3, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(respawns()[2].attrs).toMatchObject({ reason: 'exited', consecutive: 2 })
    expect(fakeMpv.children).toHaveLength(5)
    expect(getState().state).toBe('playing')
  })
})
