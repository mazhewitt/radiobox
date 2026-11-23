/**
 * Live-radio stall episodes, end to end through the Player's public surface
 * and the GET /state route, against the fake mpv (tests/support/fakeMpv.ts):
 *
 * - the 10-minute give-up surfaces on /state as error /
 *   playback_stalled_repeatedly, never as silent "playing", and nothing in
 *   the resolver speaks (or calls out to anything that could) at the give-up;
 * - whatever ends an episode (playback advancing, /stop, a user /seek on the
 *   station, a fresh /play) gives the next stall a fresh episode: consecutive back at 1
 *   AND a fresh 10-minute ceiling, and a booked backoff respawn is cancelled,
 *   except after a seek that reached no stream, where it stays as the fresh
 *   episode's first attempt.
 *
 * Each "fresh ceiling" case lets the old episode run 8 minutes first, so a
 * ceiling that was not reset would give up about 2 minutes into the new one.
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
  seekPlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerPlayRoute } from '../../../src/playRoute.js'
import type { Resolver } from '../../../src/resolver/index.js'

const LIVE: ContentRef = {
  url: 'https://media.example.invalid/hls/uk/bbc_radio_fourfm.m3u8',
  title: 'Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
  cookieRequired: false,
}

const TEN_MINUTES_MS = 600_000
const OLD_EPISODE_MS = 480_000
/** Past the longest backoff step (30 s) a booked respawn can wait. */
const BEYOND_BACKOFF_S = 40

// ── Span capture (serialised stderr JSON lines, as the log shipper reads them) ──

let stderrLines: string[] = []

interface Span {
  stage: string
  t_start_unix_ns: number
  attrs: Record<string, unknown>
}

function allSpans(): Span[] {
  const out: Span[] = []
  for (const line of stderrLines) {
    try {
      const o = JSON.parse(line)
      if (o && typeof o.stage === 'string') out.push(o as Span)
    } catch { /* not a span */ }
  }
  return out
}

function respawns(): Span[] {
  return allSpans().filter((s) => s.stage === 'resolver.mpv.respawn' && s.attrs.reason !== 'playback_stalled_repeatedly')
}

function giveUps(): Span[] {
  return allSpans().filter((s) => s.stage === 'resolver.mpv.respawn' && s.attrs.reason === 'playback_stalled_repeatedly')
}

const startMs = (s: Span): number => Math.round(s.t_start_unix_ns / 1_000_000)
const gaveUp = (): boolean => getState().error?.message.includes('playback_stalled_repeatedly') === true

// ── Harness ──────────────────────────────────────────────────────────────────

let app: FastifyInstance
let fetchSpy: ReturnType<typeof vi.fn>

async function stateRoute(): Promise<Record<string, any>> {
  const res = await drive(app.inject({ method: 'GET', url: '/state' }), { stepMs: 100 })
  expect(res.statusCode).toBe(200)
  return res.json()
}

async function playPlaying(ref: ContentRef): Promise<FakeMpvChild> {
  await drive(startPlayback(ref))
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

async function healthyFor(child: FakeMpvChild, seconds: number): Promise<void> {
  for (let i = 0; i < seconds; i++) {
    child.tickPlaybackTime(1)
    await advance(1_000, { stepMs: 100 })
  }
}

/** /play `ref`, play healthily, then freeze until the first watchdog respawn. Returns that respawn's time. */
async function firstStall(ref: ContentRef): Promise<number> {
  const first = await playPlaying(ref)
  await healthyFor(first, 3)
  const before = respawns().length
  await advanceUntil(() => respawns().length === before + 1, { stepMs: 100, maxMs: 15_000 })
  await flushIo()
  expect(respawns()[before].attrs).toMatchObject({ consecutive: 1 })
  return startMs(respawns()[before])
}

/** Keep the stall going (every mpv frozen) for `ms`; ends with a respawned mpv playing, no give-up. */
async function stallOn(ms: number): Promise<void> {
  await advance(ms, { stepMs: 500 })
  await advanceUntil(() => getState().state === 'playing', { stepMs: 100, maxMs: 40_000 })
  await flushIo()
  expect(gaveUp()).toBe(false)
  expect(respawns().length).toBeGreaterThan(5)
}

/** The current mpv exits: the next backoff respawn is booked, mpv is gone. */
async function bookRespawn(): Promise<void> {
  fakeMpv.latest().exit(2)
  await flushIo()
  expect(getState().state).toBe('loading')
}

/** Every mpv stays frozen: the give-up comes a full 10 minutes after `freshStartMs`, not before. */
async function expectFreshCeiling(freshStartMs: number): Promise<void> {
  const giveUpsBefore = giveUps().length
  await advanceUntil(gaveUp, { stepMs: 500, maxMs: TEN_MINUTES_MS + 60_000 })
  const at = Date.now()
  expect(at - freshStartMs).toBeGreaterThanOrEqual(TEN_MINUTES_MS)
  expect(at - freshStartMs).toBeLessThan(TEN_MINUTES_MS + 40_000)
  expect(giveUps()).toHaveLength(giveUpsBefore + 1)
}

beforeAll(async () => {
  app = Fastify()
  registerPlayRoute(app, { resolver: {} as Resolver })
  await app.ready()
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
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
  fetchSpy = vi.fn(async () => new Response('{}', { status: 200 }))
  vi.stubGlobal('fetch', fetchSpy)
  useFakeClock()
  fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100, duration: 3_000 } })
})

afterEach(async () => {
  await drive(stopPlayback())
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  fakeMpv.reset()
})

describe('repeated stalls surface as a playback error rather than silence', () => {
  // spec: live-radio/repeated-stalls-surface-as-a-playback-error-rather-than-silence
  it('10 minutes of stalling live radio: GET /state reports error / playback_stalled_repeatedly, not playing, and nothing is spoken', async () => {
    const stallAt = await firstStall(LIVE)
    expect((await stateRoute()).state).toBe('playing')

    await advanceUntil(gaveUp, { stepMs: 500, maxMs: TEN_MINUTES_MS + 60_000 })
    await flushIo()
    expect(Date.now() - stallAt).toBeGreaterThanOrEqual(TEN_MINUTES_MS)

    // Observable on the orchestrator's /state polling path.
    const state = await stateRoute()
    expect(state.state).toBe('error')
    expect(state.error.message).toContain('playback_stalled_repeatedly')
    // Not masked as silent audio: it stays error, nothing respawns into "playing".
    const children = fakeMpv.children.length
    await advance(60_000, { stepMs: 500 })
    expect((await stateRoute()).state).toBe('error')
    expect(fakeMpv.children).toHaveLength(children)

    // No spoken notice: the resolver calls out to nothing (no TTS, no
    // orchestrator announce) and emits no speech span for the give-up.
    expect(fetchSpy).not.toHaveBeenCalled()
    expect(allSpans().filter((s) => /tts|speak|announce|notice/i.test(s.stage))).toEqual([])
  })
})

describe('retrying stops when the content is no longer wanted or playback recovers', () => {
  // spec: live-radio/retrying-stops-when-the-content-is-no-longer-wanted-or-playback-recovers
  it('playback advancing ends the episode: the next stall is consecutive 1 with a fresh 10-minute ceiling', async () => {
    await firstStall(LIVE)
    await stallOn(OLD_EPISODE_MS)

    await healthyFor(fakeMpv.latest(), 3)
    const before = respawns().length
    await advanceUntil(() => respawns().length === before + 1, { stepMs: 100, maxMs: 15_000 })
    expect(respawns()[before].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
    await expectFreshCeiling(startMs(respawns()[before]))
  })

  // spec: live-radio/retrying-stops-when-the-content-is-no-longer-wanted-or-playback-recovers
  it('/stop cancels a booked respawn, and the next stall is consecutive 1 with a fresh 10-minute ceiling', async () => {
    await firstStall(LIVE)
    await stallOn(OLD_EPISODE_MS)
    await bookRespawn()
    const children = fakeMpv.children.length
    const respawned = respawns().length

    expect((await drive(stopPlayback())).state).toBe('idle')
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(children)
    expect(respawns()).toHaveLength(respawned)
    expect(getState().state).toBe('idle')

    await expectFreshCeiling(await firstStall(LIVE))
  })

  // spec: live-radio/retrying-stops-when-the-content-is-no-longer-wanted-or-playback-recovers
  it('a fresh /play cancels a booked respawn: it never restarts the new playback', async () => {
    await firstStall(LIVE)
    await stallOn(OLD_EPISODE_MS)
    await bookRespawn()
    const respawned = respawns().length

    // The new mpv plays healthily (no stall of its own) well past the booked
    // respawn's due time (at most one 30 s backoff step): it never fires.
    const fresh = await playPlaying(LIVE)
    const children = fakeMpv.children.length
    await healthyFor(fresh, BEYOND_BACKOFF_S)
    expect(fakeMpv.children).toHaveLength(children)
    expect(fakeMpv.latest()).toBe(fresh)
    expect(respawns()).toHaveLength(respawned)
    expect(getState().state).toBe('playing')
  })

  // spec: live-radio/retrying-stops-when-the-content-is-no-longer-wanted-or-playback-recovers
  it('a fresh /play ends the episode: its stall is consecutive 1 with a fresh 10-minute ceiling', async () => {
    await firstStall(LIVE)
    await stallOn(OLD_EPISODE_MS)
    await bookRespawn()
    const respawned = respawns().length

    await playPlaying(LIVE)
    await advanceUntil(() => respawns().length === respawned + 1, { stepMs: 100, maxMs: 15_000 })
    expect(respawns()[respawned].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
    await expectFreshCeiling(startMs(respawns()[respawned]))
  })

  // spec: live-radio/retrying-stops-when-the-content-is-no-longer-wanted-or-playback-recovers
  it('a user rewind on a playing live station ends the episode: the next stall is consecutive 1 with a fresh 10-minute ceiling', async () => {
    await firstStall(LIVE)
    await stallOn(OLD_EPISODE_MS)
    const respawned = respawns().length

    const result = await drive(seekPlayback(60, 'relative_back_from_live'))
    expect(result).toMatchObject({ ok: true })
    await flushIo()
    expect(fakeMpv.latest().args.join(' ')).toContain('/live-shim/bbc_radio_fourfm.m3u8')

    await advanceUntil(() => respawns().length === respawned + 1, { stepMs: 100, maxMs: 15_000 })
    expect(respawns()[respawned].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
    await expectFreshCeiling(startMs(respawns()[respawned]))
  })

  // spec: live-radio/retrying-stops-when-the-content-is-no-longer-wanted-or-playback-recovers
  it('a user rewind on live radio while a respawn is booked cancels it: it never restarts the shim', async () => {
    await firstStall(LIVE)
    await stallOn(OLD_EPISODE_MS)
    await bookRespawn()
    const respawned = respawns().length

    const result = await drive(seekPlayback(60, 'relative_back_from_live'))
    expect(result).toMatchObject({ ok: true })
    await flushIo()
    const shim = fakeMpv.latest()
    expect(shim.args.join(' ')).toContain('/live-shim/bbc_radio_fourfm.m3u8')
    const children = fakeMpv.children.length

    // The shim plays healthily well past the booked respawn's due time.
    await healthyFor(shim, BEYOND_BACKOFF_S)
    expect(fakeMpv.children).toHaveLength(children)
    expect(fakeMpv.latest()).toBe(shim)
    expect(respawns()).toHaveLength(respawned)
    expect(getState().state).toBe('playing')
  })

  // spec: live-radio/retrying-stops-when-the-content-is-no-longer-wanted-or-playback-recovers
  it('a live-radio seek that reaches no stream keeps the booked respawn as the fresh episode\'s first attempt, with a fresh ceiling', async () => {
    await firstStall(LIVE)
    await stallOn(OLD_EPISODE_MS)
    await bookRespawn()
    const respawned = respawns().length
    const children = fakeMpv.children.length

    // Forward on the master is already at the live edge: no stream is spawned.
    const result = await drive(seekPlayback(undefined, 'relative_within_buffer', 30))
    expect(result).toMatchObject({ ok: true, status: 'at_live_edge' })
    const seekAt = Date.now()
    expect(fakeMpv.children).toHaveLength(children)

    // The booked respawn still runs (not cancelled), as attempt 1 of a fresh episode.
    await advanceUntil(() => fakeMpv.children.length === children + 1, { stepMs: 100, maxMs: 40_000 })
    await flushIo()
    expect(respawns()).toHaveLength(respawned + 1)
    expect(respawns()[respawned].attrs).toMatchObject({ consecutive: 1 })
    expect(fakeMpv.latest().args.join(' ')).toContain(LIVE.url)
    await expectFreshCeiling(seekAt)
  })
})
