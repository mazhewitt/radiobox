/**
 * Spawn-to-playing timeout and stall recovery, pinned through the Player's
 * public surface against a fake mpv serving real IPC on a unix socket
 * (tests/support/fakeMpv.ts). Today's behaviour (openspec/specs/live-radio,
 * "Live-radio playback recovers from mid-stream stalls without user
 * intervention"; ADR 0001, Playout lifetime).
 *
 * Programme step 1 (.scratch/architecture-debt-survey/07-…, "Step 1 — test
 * harness"): the refactor units must leave this file byte-for-byte unchanged,
 * so it imports only the Player's exported functions and init* config, and
 * mocks only process/timer boundaries — never a resolver module.
 *
 * Deliberately not asserted anywhere below (step 2 changes them, see
 * openspec/changes/resolver-playback-pause-and-respawn-fixes): what `/state`
 * says between the resolver's own kill of a live mpv and the replacement
 * spawn (row D), /pause while a respawn is booked (row A), terminal events
 * while paused (row B), and the ledger across a resolver-initiated swap (row F).
 *
 * Not reachable here, so dropped deliberately (the old seam tests reached them
 * only through the kill-override and direct-respawn test seams):
 * - the reason code a teardown passes to the state machine: `/state` carries
 *   only `error.code` and `error.message`, so the message is what is pinned;
 * - performWatchdogRespawn's own in-flight guard: the tick's guard stops a
 *   second tick decision, and a booking is never made while a respawn is in
 *   flight, so only a booking that outlived its episode could reach it, which
 *   is a replacement-marker collision (row E);
 * - the tick evaluator's `paused` branch: the tick timer stops on every
 *   transition out of `playing`, so the tick never sees a paused state.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, advance, advanceUntil, drive, flushIo, DROP, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  pausePlayback,
  unpausePlayback,
  seekPlayback,
  duckPlayback,
  restorePlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'

const LIVE: ContentRef = {
  url: 'https://media.example.invalid/hls/uk/bbc_radio_fourfm.m3u8',
  title: 'Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
  cookieRequired: false,
}
const LIVE_WW: ContentRef = { ...LIVE, url: 'https://media.example.invalid/hls/nonuk/bbc_radio_fourfm.m3u8' }
const EPISODE: ContentRef = {
  url: 'https://media.example.invalid/podcasts/episode-1.mp3',
  title: 'Episode 1',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
}

const TEN_MINUTES_MS = 600_000

/** A pending public call whose rejection the test does not care about. */
function quietly<T>(p: Promise<T>): Promise<T | undefined> {
  return p.catch(() => undefined)
}

// ── Span capture ────────────────────────────────────────────────────────────
// Outside a request, spans are written to stderr as JSON lines. Parse the
// serialised line, as the log shipper does.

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

/** Watchdog respawns (not give-ups), in order. */
function respawns(): Span[] {
  return spans('resolver.mpv.respawn').filter((s) => s.attrs.reason !== 'playback_stalled_repeatedly')
}

function giveUps(): Span[] {
  return spans('resolver.mpv.respawn').filter((s) => s.attrs.reason === 'playback_stalled_repeatedly')
}

const startMs = (s: Span): number => Math.round(s.t_start_unix_ns / 1_000_000)

function gaps(list: Span[]): number[] {
  return list.slice(1).map((s, i) => startMs(s) - startMs(list[i]))
}

// ── Driving helpers ─────────────────────────────────────────────────────────

/** /play `ref` against an autoPlay fake mpv; it reaches `playing`. */
async function playPlaying(ref: ContentRef): Promise<FakeMpvChild> {
  await drive(startPlayback(ref))
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

/** Healthy playback: `seconds` one-second playback-time advances. */
async function healthyFor(child: FakeMpvChild, seconds: number): Promise<void> {
  for (let i = 0; i < seconds; i++) {
    child.tickPlaybackTime(1)
    await advance(1_000, { stepMs: 100 })
  }
}

/** /play `ref`, play healthily, then freeze until the first watchdog respawn has spawned its mpv. */
async function firstStall(ref: ContentRef = LIVE): Promise<{ first: FakeMpvChild; second: FakeMpvChild; stallAt: number }> {
  const first = await playPlaying(ref)
  await healthyFor(first, 3)
  await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 10_000 })
  await flushIo()
  expect(fakeMpv.children).toHaveLength(2)
  return { first, second: fakeMpv.latest(), stallAt: startMs(respawns()[0]) }
}

/**
 * Every mpv reports a frozen playback-time: the stall persists through every
 * respawn until the watchdog's tick gives up at the 10-minute ceiling.
 */
async function stallUntilTickGiveUp(ref: ContentRef = LIVE): Promise<{ stallAt: number; lingering: FakeMpvChild }> {
  const { stallAt } = await firstStall(ref)
  // Not merely `error`: the resolver's own kill of each stalled mpv can flash
  // other errors on the way (row D), so wait for the give-up itself.
  await advanceUntil(() => getState().error?.message.includes('playback_stalled_repeatedly') === true, { stepMs: 500, maxMs: 700_000 })
  await flushIo()
  return { stallAt, lingering: fakeMpv.latest() }
}

beforeAll(() => {
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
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
  // Clears duck bookkeeping a test left behind (mpv is gone by now).
  await drive(restorePlayback())
  vi.useRealTimers()
  vi.restoreAllMocks()
  fakeMpv.reset()
})

// ── Spawn-to-playing timeout ────────────────────────────────────────────────

describe('spawn-to-playing timeout (15 s)', () => {
  it("fails a spawn that never reports playing ('mpv did not start playback within 15s') and SIGTERMs it", async () => {
    useFakeClock()
    const t0 = Date.now()
    await drive(startPlayback(LIVE))
    const child = fakeMpv.latest()
    expect(getState().state).toBe('loading')

    await advance(t0 + 14_900 - Date.now(), { stepMs: 100 })
    expect(getState().state).toBe('loading')
    expect(child.signals).toEqual([])

    await advance(200)
    expect(getState()).toMatchObject({
      state: 'error',
      error: { code: -1, message: 'mpv did not start playback within 15s' },
    })
    expect(child.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(1)
  })

  // spec: live-radio/a-uk-play-chosen-on-the-timeout-rule-falls-back-to-ww-when-it-fails
  it("a replaced spawn's timer does not touch its successor; the successor's own timer still fires (stall-recovery 03)", async () => {
    useFakeClock()
    const spawnedAt: number[] = []
    fakeMpv.onSpawn(() => { spawnedAt.push(Date.now()) })

    await drive(startPlayback(LIVE))
    await advance(8_000, { stepMs: 100 })
    expect(getState().state).toBe('loading')

    await drive(startPlayback(LIVE_WW))
    expect(fakeMpv.children).toHaveLength(2)
    const [uk, ww] = fakeMpv.children
    expect(ww.url).toBe(LIVE_WW.url)
    expect(uk.signals).toEqual(['SIGTERM'])
    expect(getState().state).toBe('loading')

    // The UK spawn's timer would have fired at spawnedAt[0] + 15 s.
    await advance(spawnedAt[0] + 15_500 - Date.now(), { stepMs: 100 })
    expect(getState().state).toBe('loading')
    expect(ww.signals).toEqual([])

    await advance(spawnedAt[1] + 14_900 - Date.now(), { stepMs: 100 })
    expect(getState().state).toBe('loading')
    await advance(200)
    expect(getState()).toMatchObject({ state: 'error', error: { message: 'mpv did not start playback within 15s' } })
    expect(ww.signals).toEqual(['SIGTERM'])
  })

  it('a timeout that fires while the queue is busy re-checks loading when it runs: playing by then, it does nothing', async () => {
    useFakeClock()
    const spawnedAt: number[] = []
    fakeMpv.onSpawn(() => { spawnedAt.push(Date.now()) })
    await drive(startPlayback(LIVE))
    const child = fakeMpv.latest()
    await advance(spawnedAt[0] + 14_500 - Date.now(), { stepMs: 100 })
    expect(getState().state).toBe('loading')

    // A seek holds the playback queue across the timer (IPC timeout is 1 s).
    const held = child.hold('seek')
    const seek = quietly(seekPlayback(30, 'absolute'))
    await held.received
    await advance(spawnedAt[0] + 15_100 - Date.now(), { stepMs: 100 })
    expect(getState().state).toBe('loading')
    expect(child.signals).toEqual([])

    // mpv starts playing while the teardown waits its turn.
    child.play()
    await flushIo()
    expect(getState().state).toBe('playing')
    held.release()
    await expect(drive(seek)).resolves.toEqual({ ok: true, positionS: 30 })
    await flushIo()

    expect(child.signals).toEqual([])
    expect(getState().state).toBe('playing')
    expect(getState().error).toBeUndefined()
    expect(fakeMpv.children).toHaveLength(1)
  })
})

// ── Stall → respawn ─────────────────────────────────────────────────────────

describe('stall → watchdog respawn', () => {
  // spec: live-radio/stalled-radio-4-stream-resumes-audibly-after-watchdog-respawn
  it('respawns live radio on the same URL, from the live edge, 6 s after playback-time stops advancing', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)
    await healthyFor(first, 2)
    first.tickPlaybackTime(1)
    const lastAdvanceAt = Date.now()

    await advance(5_500, { stepMs: 100 })
    expect(respawns()).toHaveLength(0)
    expect(fakeMpv.children).toHaveLength(1)

    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 5_000 })
    await flushIo()
    const [span] = respawns()
    expect(startMs(span) - lastAdvanceAt).toBeGreaterThanOrEqual(6_000)
    expect(startMs(span) - lastAdvanceAt).toBeLessThanOrEqual(6_500)
    expect(span.attrs).toMatchObject({ reason: 'stall', consecutive: 1, url_tier: 'tier2', last_playback_time: 103 })

    expect(first.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(2)
    const second = fakeMpv.latest()
    expect(second.url).toBe(LIVE.url)
    expect(second.hasArg('--start')).toBe(false)
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4', stationId: 'bbc_radio_fourfm' })
  })

  it('respawns on-demand content with --start at the last playback-time it saw advance', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 424.7 } })
    const { second } = await firstStall(EPISODE)
    expect(second.url).toBe(EPISODE.url)
    expect(second.arg('--start')).toBe('427')
    expect(respawns()[0].attrs).toMatchObject({ reason: 'stall', consecutive: 1, last_playback_time: 427.7 })
  })

  // spec: live-radio/playing-without-any-playback-time-is-a-stall
  it('treats playing with no playback-time at all for 10 s as a stall', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true })
    await playPlaying(LIVE)
    const playingAt = Date.now()

    await advance(9_500, { stepMs: 100 })
    expect(respawns()).toHaveLength(0)
    expect(getState().state).toBe('playing')

    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 5_000 })
    expect(startMs(respawns()[0]) - playingAt).toBeGreaterThanOrEqual(10_000)
    expect(startMs(respawns()[0]) - playingAt).toBeLessThanOrEqual(11_000)
    expect(respawns()[0].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
  })

  // spec: latency-observability/respawn-span-captures-watchdog-recovery
  // spec: latency-observability/backoff-respawns-each-emit-a-span
  // spec: live-radio/a-second-stall-shortly-after-a-respawn-is-retried-after-a-backoff-not-surfaced-as-an-error
  it('while the stall persists, respawns are spaced at least 5, 10, 20, 30, 30 s apart, consecutive counting up', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    await firstStall(LIVE)
    await advanceUntil(() => respawns().length === 6, { stepMs: 100, maxMs: 120_000 })
    await flushIo()

    const list = respawns()
    expect(list.map((s) => s.attrs.consecutive)).toEqual([1, 2, 3, 4, 5, 6])
    expect(list.every((s) => s.attrs.reason === 'stall')).toBe(true)
    const g = gaps(list)
    expect(g[0]).toBeGreaterThanOrEqual(5_000)
    // The tick runs every 500 ms: a respawn waits for the first tick past its step.
    for (const [i, step] of [[1, 10_000], [2, 20_000], [3, 30_000], [4, 30_000]] as const) {
      expect(g[i]).toBeGreaterThanOrEqual(step)
      expect(g[i]).toBeLessThanOrEqual(step + 500)
    }
    expect(fakeMpv.children.every((c) => c.url === LIVE.url)).toBe(true)
    expect(fakeMpv.children).toHaveLength(7)
    expect(getState().state).toBe('playing')
  })

  // spec: latency-observability/respawn-span-captures-watchdog-recovery
  it('playback advancing ends the episode: the next stall respawns at once with consecutive 1', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second } = await firstStall(LIVE)
    await healthyFor(second, 3)
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    expect(respawns()[1].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
  })

  it("the respawn's kill waits for a queued op already talking to mpv (a duck)", async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)
    await healthyFor(first, 2)
    first.tickPlaybackTime(1)
    const lastAdvanceAt = Date.now()
    await advance(5_600, { stepMs: 100 })
    expect(respawns()).toHaveLength(0)

    // The stall tick lands between +6.0 s and +6.5 s; the duck's IPC timeout at +6.6 s.
    const held = first.hold(['set_property', 'volume'])
    const duck = duckPlayback(6)
    await held.received
    await advance(lastAdvanceAt + 6_550 - Date.now(), { stepMs: 50 })
    expect(first.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(1)

    // No clock movement: the respawn, already decided and queued, runs once the duck replies.
    held.release()
    await expect(duck).resolves.toMatchObject({ ducked: true })
    await flushIo()
    expect(first.signals).toEqual(['SIGTERM'])
    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 5_000 })
    expect(respawns()[0].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
    expect(fakeMpv.children).toHaveLength(2)
  })

  it('a stall tick while a respawn is still queued does not count as another attempt', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)
    await healthyFor(first, 2)
    first.tickPlaybackTime(1)
    await advance(5_600, { stepMs: 100 })

    // Nine unanswered ducks hold the queue ~9 s (1 s IPC timeout each): long
    // enough for the stall to be re-detected (6 s) behind the queued respawn.
    first.respond(['set_property', 'volume'], () => DROP)
    const ducks = Array.from({ length: 9 }, () => quietly(duckPlayback(6)))
    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 15_000 })
    await drive(Promise.all(ducks))
    await flushIo()
    expect(fakeMpv.children).toHaveLength(2)
    const firstRespawnAt = startMs(respawns()[0])

    // The new mpv stalls too: the next respawn is attempt 2, 5 s after the first.
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 20_000 })
    expect(respawns()[1].attrs).toMatchObject({ reason: 'stall', consecutive: 2 })
    expect(startMs(respawns()[1]) - firstRespawnAt).toBeLessThan(10_000)
    expect(fakeMpv.children).toHaveLength(3)
  })

  // spec: latency-observability/respawn-span-captures-watchdog-recovery
  // spec: live-radio/a-pause-suspends-retrying-without-resetting-the-episode
  it('a pause suspends retrying without resetting the episode', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second } = await firstStall(LIVE)
    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused' })

    await advance(60_000, { stepMs: 500 })
    expect(respawns()).toHaveLength(1)
    expect(fakeMpv.children).toHaveLength(2)
    expect(second.signals).toEqual([])

    await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'playing' })
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    expect(respawns()[1].attrs).toMatchObject({ reason: 'stall', consecutive: 2 })
  })
})

// ── Terminal outcomes inside a stall episode feed the backoff ───────────────

describe('a fast-failing respawn feeds the backoff', () => {
  // spec: live-radio/a-fast-failing-respawn-feeds-the-backoff-instead-of-ending-playback
  it('an mpv that exits after a respawn books the next one: loading meanwhile, spaced exactly 5, 10, 20, 30, 30 s', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    await firstStall(LIVE)

    for (let n = 2; n <= 6; n++) {
      const child = fakeMpv.latest()
      child.exit(2)
      await flushIo()
      expect(getState().state).toBe('loading')
      expect(getState().error).toBeUndefined()
      await advanceUntil(() => respawns().length === n, { stepMs: 100, maxMs: 40_000 })
      await flushIo()
    }

    const list = respawns()
    expect(list.map((s) => s.attrs.reason)).toEqual(['stall', 'exited', 'exited', 'exited', 'exited', 'exited'])
    expect(list.map((s) => s.attrs.consecutive)).toEqual([1, 2, 3, 4, 5, 6])
    expect(gaps(list)).toEqual([5_000, 10_000, 20_000, 30_000, 30_000])
    expect(fakeMpv.children).toHaveLength(7)
    expect(fakeMpv.children.every((c) => c.url === LIVE.url)).toBe(true)
    expect(getState().state).toBe('playing')
  })

  it('an end of stream after a respawn books the next one instead of stopping', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second } = await firstStall(LIVE)
    second.emitProperty('eof-reached', true)
    await flushIo()
    expect(getState().state).toBe('loading')

    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    expect(respawns()[1].attrs).toMatchObject({ reason: 'ended', consecutive: 2 })
    expect(gaps(respawns())).toEqual([5_000])
  })

  it('an idle-active end after a respawn books the next one instead of stopping', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second } = await firstStall(LIVE)
    second.emitProperty('idle-active', true)
    await flushIo()
    expect(getState().state).toBe('loading')
    expect(second.signals).toEqual([])

    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(respawns()[1].attrs).toMatchObject({ reason: 'ended', consecutive: 2 })
    expect(gaps(respawns())).toEqual([5_000])
    expect(fakeMpv.children).toHaveLength(3)
    expect(getState().state).toBe('playing')
  })

  it("mpv's bare idle-active event after a respawn books the next one instead of stopping", async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second } = await firstStall(LIVE)
    second.emitEvent({ event: 'idle-active', data: true })
    await flushIo()
    expect(getState().state).toBe('loading')

    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    expect(respawns()[1].attrs).toMatchObject({ reason: 'ended', consecutive: 2 })
    expect(gaps(respawns())).toEqual([5_000])
  })

  // spec: live-radio/a-fast-failing-respawn-feeds-the-backoff-instead-of-ending-playback
  it('a respawn that itself fails books the next one instead of playback_respawn_failed', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    // The watchdog's first respawn cannot spawn mpv at all.
    fakeMpv.onSpawn(() => {
      if (fakeMpv.children.length === 2) throw new Error('spawn mpv EAGAIN (fake)')
    })
    const first = await playPlaying(LIVE)
    await healthyFor(first, 3)
    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(getState().state).toBe('loading')
    expect(getState().error).toBeUndefined()

    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    const list = respawns()
    expect(list.map((s) => s.attrs.reason)).toEqual(['stall', 'respawn_failed'])
    expect(list.map((s) => s.attrs.consecutive)).toEqual([1, 2])
    expect(gaps(list)[0]).toBeGreaterThanOrEqual(5_000)
    expect(fakeMpv.children).toHaveLength(3)
    expect(fakeMpv.latest().url).toBe(LIVE.url)
    expect(getState().state).toBe('playing')
  })

  // spec: live-radio/a-fast-failing-respawn-feeds-the-backoff-instead-of-ending-playback
  it('a respawn that never reaches playing within 15 s books the next one instead of playback_failed_to_start', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)
    await healthyFor(first, 3)
    fakeMpv.defaults({ autoPlay: false })
    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 10_000 })
    const second = fakeMpv.latest()
    expect(getState().state).toBe('loading')

    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 20_000 })
    await flushIo()
    expect(respawns()[1].attrs).toMatchObject({ reason: 'failed_to_start', consecutive: 2 })
    expect(gaps(respawns())[0]).toBeGreaterThanOrEqual(15_000)
    expect(second.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(3)
    expect(getState().state).toBe('loading')
    expect(getState().error).toBeUndefined()
  })

  // spec: latency-observability/repeat-stall-span-surfaces-as-error-rather-than-respawn
  // spec: live-radio/a-fast-failing-respawn-feeds-the-backoff-instead-of-ending-playback
  it('at the 10-minute ceiling the episode ends in error / playback_stalled_repeatedly, and nothing respawns after', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { stallAt } = await firstStall(LIVE)

    let exits = 0
    while (getState().state !== 'error') {
      const before = fakeMpv.children.length
      fakeMpv.latest().exit(2)
      exits += 1
      await flushIo()
      if (getState().state === 'error') break
      expect(getState().state).toBe('loading')
      expect(Date.now() - stallAt).toBeLessThan(TEN_MINUTES_MS)
      await advanceUntil(() => fakeMpv.children.length > before, { stepMs: 500, maxMs: 40_000 })
      await flushIo()
    }
    const gaveUpAt = Date.now()

    expect(gaveUpAt - stallAt).toBeGreaterThanOrEqual(TEN_MINUTES_MS)
    expect(gaveUpAt - stallAt).toBeLessThan(TEN_MINUTES_MS + 30_000)
    expect(getState().error?.message).toMatch(/^Watchdog: playback_stalled_repeatedly \(stall_ms=\d+, consecutive=\d+\)$/)
    const attempts = respawns().length
    expect(exits).toBe(attempts)
    expect(giveUps()).toHaveLength(1)
    expect(giveUps()[0].attrs).toMatchObject({ attempts, consecutive: attempts + 1, url_tier: 'tier2' })
    expect(getState().error?.message).toContain(`consecutive=${attempts + 1}`)

    const children = fakeMpv.children.length
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(children)
    expect(getState().state).toBe('error')
  })
})

describe('with no stall episode, terminal outcomes behave as before', () => {
  // spec: live-radio/a-fast-failing-respawn-feeds-the-backoff-instead-of-ending-playback
  it('an mpv exit is error / playback_exited and nothing respawns', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const child = await playPlaying(LIVE)
    await healthyFor(child, 2)
    child.exit(2)
    await flushIo()
    expect(getState()).toMatchObject({ state: 'error', error: { code: 2, message: 'mpv exited unexpectedly with code 2' } })

    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(1)
    expect(respawns()).toHaveLength(0)
  })

  it('an idle-active end of stream is stopped', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const child = await playPlaying(LIVE)
    await healthyFor(child, 2)
    child.emitProperty('idle-active', true)
    await flushIo()
    expect(getState().state).toBe('stopped')

    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(1)
  })
})

// ── User intent ends the episode and cancels a booking ──────────────────────

describe('stop and a fresh /play end the episode', () => {
  // spec: latency-observability/respawn-span-captures-watchdog-recovery
  it('/stop cancels a booked respawn: nothing restarts playback', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second } = await firstStall(LIVE)
    second.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')

    await expect(drive(stopPlayback())).resolves.toMatchObject({ state: 'idle' })
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(2)
    expect(respawns()).toHaveLength(1)
  })

  it('a booked respawn that fires after a queued /stop does nothing once the stop has run', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second, stallAt } = await firstStall(LIVE)
    // An end of stream books the next respawn for stallAt + 5 s; mpv stays up.
    second.emitProperty('eof-reached', true)
    await flushIo()
    expect(getState().state).toBe('loading')
    await advance(stallAt + 4_500 - Date.now(), { stepMs: 100 })

    // A seek holds the queue (IPC timeout 1 s); /stop queues behind it; then the booking fires.
    const held = second.hold('seek')
    const seek = quietly(seekPlayback(30, 'absolute'))
    await held.received
    const stop = stopPlayback()
    await advance(stallAt + 5_100 - Date.now(), { stepMs: 100 })
    expect(fakeMpv.children).toHaveLength(2)

    held.release()
    await drive(seek)
    await expect(drive(stop)).resolves.toMatchObject({ state: 'idle' })
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(2)
    expect(respawns()).toHaveLength(1)
    expect(getState().state).toBe('idle')
  })

  // spec: latency-observability/respawn-span-captures-watchdog-recovery
  it('a fresh /play of the same station cancels a booked respawn and resets the ledger', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second } = await firstStall(LIVE)
    second.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')

    await playPlaying(LIVE)
    expect(fakeMpv.children).toHaveLength(3)
    // Past the booked respawn's 5 s step: it does not fire.
    await advance(5_500, { stepMs: 100 })
    expect(fakeMpv.children).toHaveLength(3)
    expect(respawns()).toHaveLength(1)

    // The new stream never advances: its stall starts a fresh episode.
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    expect(respawns()[1].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
  })

  it('after a fresh /play cancels a booking, the new stream exiting is an ordinary playback_exited', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { second } = await firstStall(LIVE)
    second.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')

    const third = await playPlaying(LIVE)
    third.exit(2)
    await flushIo()
    expect(getState()).toMatchObject({ state: 'error', error: { message: 'mpv exited unexpectedly with code 2' } })
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(3)
  })
})

// ── Playout lifetime: error and the ledger after a give-up ──────────────────

describe('after the watchdog tick gives up (ADR 0001, Playout lifetime)', () => {
  it('gives up at the ceiling on the tick without killing the stalled mpv', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { stallAt, lingering } = await stallUntilTickGiveUp(LIVE)

    expect(getState().error?.message).toMatch(/^Watchdog: playback_stalled_repeatedly \(stall_ms=\d+, consecutive=\d+\)$/)
    expect(Date.now() - stallAt).toBeGreaterThanOrEqual(TEN_MINUTES_MS)
    expect(giveUps()).toHaveLength(1)
    expect(giveUps()[0].attrs).toMatchObject({ attempts: respawns().length, consecutive: respawns().length + 1 })
    expect(lingering.signals).toEqual([])
    expect(lingering.exited).toBe(false)

    const children = fakeMpv.children.length
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(children)
    expect(getState().state).toBe('error')
  })

  it('the ledger lingers: the stalled mpv exiting later gives up again at once instead of playback_exited', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { lingering } = await stallUntilTickGiveUp(LIVE)
    const children = fakeMpv.children.length

    lingering.exit(2)
    await flushIo()
    expect(getState().state).toBe('error')
    expect(getState().error?.message).toContain('playback_stalled_repeatedly')
    expect(giveUps()).toHaveLength(2)
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(children)
  })

  it('a fresh /play of the same station after the give-up gets a fresh ledger', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    await stallUntilTickGiveUp(LIVE)
    const before = respawns().length

    // The new stream never advances: with the old ledger it would give up at once.
    await playPlaying(LIVE)
    await advanceUntil(() => respawns().length === before + 1, { stepMs: 100, maxMs: 10_000 })
    expect(respawns()[before].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
    expect(getState().state).toBe('playing')
  })

  it('an in-stream seek is accepted from error, reaches the stalled mpv, and does not leave error', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { lingering } = await stallUntilTickGiveUp(LIVE)
    const children = fakeMpv.children.length

    await expect(drive(seekPlayback(30, 'absolute'))).resolves.toEqual({ ok: true, positionS: 30 })
    expect(lingering.sent('seek')).toEqual([['seek', 30, 'absolute']])
    expect(fakeMpv.children).toHaveLength(children)
    await advance(10_000, { stepMs: 500 })
    expect(getState().state).toBe('error')
    expect(getState().error?.message).toContain('playback_stalled_repeatedly')
  })

  // A respawned shim opens a NEW snapshot whose end is about now; without a
  // --start it opens at its oldest point, ~6 h back (the 2026-11-03 Woman's
  // Hour symptom via a stall). It keeps the listener's lag behind live:
  // (duration - time-pos) + seconds since that shim was spawned
  // (live-rewind-lands-on-target, .scratch/live-rewind-position-loss/01).
  it('a stall on a rewound shim respawns the shim at the same lag behind live, not at its oldest point', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const shimSpawnedAt: number[] = []
    fakeMpv.onSpawn((c) => {
      if (typeof c.url === 'string' && c.url.includes('/live-shim/')) {
        // As real mpv reports it after --start=-600 on a 3600 s snapshot.
        c.setProperty('duration', 3_600)
        c.setProperty('playback-time', 3_000)
        shimSpawnedAt.push(Date.now())
      }
    })
    await playPlaying(LIVE)
    await expect(drive(seekPlayback(600, 'relative_back_from_live'))).resolves.toEqual({ ok: true, rewoundS: 600, swapped: true })
    const shim = fakeMpv.latest()
    expect(shim.arg('--start')).toBe('-600')
    await flushIo()
    const before = respawns().length

    await healthyFor(shim, 3)
    await advanceUntil(() => respawns().length === before + 1, { stepMs: 100, maxMs: 10_000 })
    await flushIo()

    const respawned = fakeMpv.latest()
    expect(respawned).not.toBe(shim)
    expect(respawned.url).toBe(shim.url)
    // Played 3 s at 1x (lag unchanged), then stalled: the lag grew by every
    // second nobody heard, up to the replacement's spawn.
    expect(shimSpawnedAt).toHaveLength(2)
    const expectedLag = (3_600 - 3_003) + (shimSpawnedAt[1] - shimSpawnedAt[0]) / 1000
    const start = Number(respawned.arg('--start'))
    expect(start).toBeLessThan(0)
    expect(Math.abs(-start - expectedLag)).toBeLessThanOrEqual(1)
    expect(-start).toBeGreaterThan(600)
  })

  it('a rewind from error swaps onto the live shim, plays, and a stall there starts a fresh ledger (row I)', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const { lingering } = await stallUntilTickGiveUp(LIVE)
    const children = fakeMpv.children.length
    const before = respawns().length
    fakeMpv.defaults({ properties: { 'playback-time': 100, duration: 3_600 } })

    await expect(drive(seekPlayback(60, 'relative_back_from_live'))).resolves.toEqual({ ok: true, rewoundS: 60, swapped: true })
    expect(lingering.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(children + 1)
    const shim = fakeMpv.latest()
    expect(shim.url).toMatch(/^http:\/\/127\.0\.0\.1:\d+\/live-shim\/bbc_radio_fourfm\.m3u8$/)
    expect(shim.arg('--start')).toBe('-60')
    expect(shim.sent('seek')).toEqual([])
    await flushIo()
    expect(getState().state).toBe('playing')

    // The shim stalls too: a fresh episode respawns at once, it does not give up.
    await advanceUntil(() => respawns().length === before + 1, { stepMs: 100, maxMs: 10_000 })
    expect(respawns()[before].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
    await flushIo()
    expect(fakeMpv.latest().url).toBe(shim.url)
    expect(getState().state).toBe('playing')
  })
})
