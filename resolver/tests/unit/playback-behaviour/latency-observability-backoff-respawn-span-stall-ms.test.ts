/**
 * The `resolver.mpv.respawn` span's `stall_ms` and `consecutive` on the
 * respawns after the first (openspec/specs/latency-observability, "Backoff
 * respawns each emit a span"), pinned through the Player's public surface
 * against the fake mpv (tests/support/fakeMpv.ts), as stall.test.ts does.
 *
 * stall.test.ts already pins the persistent-stall backoff spacing and the
 * reason / consecutive of each span; this file adds what it leaves out: the
 * `stall_ms` of a "no playback-time for 10 s" stall, and the `stall_ms` of
 * each respawn booked by a terminal outcome inside the episode.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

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

const LIVE: ContentRef = {
  url: 'https://media.example.invalid/hls/uk/bbc_radio_fourfm.m3u8',
  title: 'Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
  cookieRequired: false,
}

let stderrLines: string[] = []

interface Span {
  stage: string
  t_start_unix_ns: number
  attrs: Record<string, unknown>
}

function respawns(): Span[] {
  const out: Span[] = []
  for (const line of stderrLines) {
    try {
      const o = JSON.parse(line)
      if (o && o.stage === 'resolver.mpv.respawn' && o.attrs?.reason !== 'playback_stalled_repeatedly') out.push(o as Span)
    } catch { /* not a span */ }
  }
  return out
}

const startMs = (s: Span): number => Math.round(s.t_start_unix_ns / 1_000_000)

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
  await drive(restorePlayback())
  vi.useRealTimers()
  vi.restoreAllMocks()
  fakeMpv.reset()
})

describe('respawn span stall_ms on backoff respawns', () => {
  // spec: latency-observability/backoff-respawns-each-emit-a-span
  it('a playing-without-playback-time stall emits the stall span with stall_ms measured from entering playing', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true })
    await playPlaying(LIVE)
    const playingAt = Date.now()

    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 15_000 })
    const span = respawns()[0]
    expect(span.attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
    const stallMs = span.attrs.stall_ms as number
    // The tick (every 500 ms) first sees `playing` at most one tick after it began.
    expect(stallMs).toBeGreaterThanOrEqual(10_000)
    expect(stallMs).toBeLessThanOrEqual(startMs(span) - playingAt)
    expect(startMs(span) - playingAt - stallMs).toBeLessThanOrEqual(500)
  })

  // Each terminal outcome after the first (stall) respawn books the next one;
  // `trigger` makes it happen and returns the wall-clock time it happened at.
  const cases: Array<{ reason: string; trigger: (second: FakeMpvChild) => Promise<number> }> = [
    {
      reason: 'exited',
      trigger: async (second) => {
        await advance(2_000, { stepMs: 100 })
        const at = Date.now()
        second.exit(2)
        return at
      },
    },
    {
      reason: 'ended',
      trigger: async (second) => {
        await advance(2_000, { stepMs: 100 })
        const at = Date.now()
        second.emitProperty('eof-reached', true)
        return at
      },
    },
  ]
  for (const c of cases) {
    // spec: latency-observability/backoff-respawns-each-emit-a-span
    it(`a respawn booked because the previous mpv ${c.reason} emits reason ${c.reason}, stall_ms from the first stall, consecutive + 1`, async () => {
      useFakeClock()
      fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
      const first = await playPlaying(LIVE)
      await healthyFor(first, 3)
      await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 10_000 })
      await flushIo()
      const stallAt = startMs(respawns()[0])
      const terminalAt = await c.trigger(fakeMpv.latest())
      await flushIo()

      await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 20_000 })
      const [firstSpan, next] = respawns()
      expect(firstSpan.attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
      expect(next.attrs).toMatchObject({ reason: c.reason, consecutive: 2 })
      expect(next.attrs.stall_ms).toBe(terminalAt - stallAt)

      // Again on the respawned mpv: still measured from the episode's first stall.
      await flushIo()
      const againAt = await c.trigger(fakeMpv.latest())
      await flushIo()
      await advanceUntil(() => respawns().length === 3, { stepMs: 100, maxMs: 30_000 })
      const third = respawns()[2]
      expect(third.attrs).toMatchObject({ reason: c.reason, consecutive: 3 })
      expect(third.attrs.stall_ms).toBe(againAt - stallAt)
    })
  }

  // spec: latency-observability/backoff-respawns-each-emit-a-span
  it('a respawn booked because the previous respawn failed to start emits reason failed_to_start, stall_ms from the first stall, consecutive + 1', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    let spawnedAt = 0
    fakeMpv.onSpawn(() => {
      if (fakeMpv.children.length === 2) spawnedAt = Date.now()
    })
    const first = await playPlaying(LIVE)
    await healthyFor(first, 3)
    fakeMpv.defaults({ autoPlay: false })
    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 10_000 })
    const stallAt = startMs(respawns()[0])

    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 30_000 })
    expect(spawnedAt).toBeGreaterThan(0)
    const next = respawns()[1]
    expect(next.attrs).toMatchObject({ reason: 'failed_to_start', consecutive: 2 })
    // The 15 s spawn-to-playing timeout fired on the respawned mpv.
    expect(next.attrs.stall_ms).toBe(spawnedAt + 15_000 - stallAt)
  })

  // spec: latency-observability/backoff-respawns-each-emit-a-span
  it('a respawn booked because the previous respawn threw emits reason respawn_failed, stall_ms from the first stall, consecutive + 1', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    let failedAt = 0
    fakeMpv.onSpawn(() => {
      if (fakeMpv.children.length === 2) {
        failedAt = Date.now()
        throw new Error('spawn mpv EAGAIN (fake)')
      }
    })
    const first = await playPlaying(LIVE)
    await healthyFor(first, 3)
    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    const stallAt = startMs(respawns()[0])

    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 20_000 })
    expect(failedAt).toBeGreaterThan(0)
    const next = respawns()[1]
    expect(next.attrs).toMatchObject({ reason: 'respawn_failed', consecutive: 2 })
    expect(next.attrs.stall_ms).toBe(failedAt - stallAt)
  })
})
