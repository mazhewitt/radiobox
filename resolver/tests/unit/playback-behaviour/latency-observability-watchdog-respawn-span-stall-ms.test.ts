/**
 * The `resolver.mpv.respawn` span of a watchdog stall respawn carries
 * `stall_ms`: the wall-clock time since the last advancing `playback-time`
 * (openspec/specs/latency-observability, "Respawn span captures watchdog
 * recovery"). stall.test.ts pins reason / consecutive of these spans; this
 * file pins the `stall_ms` value, through the Player's public surface against
 * the fake mpv (tests/support/fakeMpv.ts).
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

/** `stall_ms` on `span` is the wall-clock time since `lastAdvanceAt`, the last advancing playback-time. */
function expectStallMsMeasuresSinceLastAdvance(span: Span, lastAdvanceAt: number): void {
  const sinceLastAdvance = startMs(span) - lastAdvanceAt
  expect(typeof span.attrs.stall_ms).toBe('number')
  const stallMs = span.attrs.stall_ms as number
  // The stall is detected 6 s after the last advance; the tick runs every 500 ms.
  expect(stallMs).toBeGreaterThanOrEqual(6_000)
  expect(stallMs).toBeLessThanOrEqual(6_500)
  // Decided on the tick just before the span opened: same wall-clock interval.
  expect(Math.abs(sinceLastAdvance - stallMs)).toBeLessThanOrEqual(500)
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

describe('watchdog stall respawn span', () => {
  // spec: latency-observability/respawn-span-captures-watchdog-recovery
  it('a stall respawn on the same URL emits reason stall, consecutive 1 and stall_ms = time since the last advancing playback-time; a later stall measures from its own last advance', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)
    await healthyFor(first, 2)
    first.tickPlaybackTime(1)
    const firstLastAdvanceAt = Date.now()

    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    const [span] = respawns()
    expect(span.attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
    expectStallMsMeasuresSinceLastAdvance(span, firstLastAdvanceAt)
    expect(first.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(2)
    const second = fakeMpv.latest()
    expect(second.url).toBe(LIVE.url)

    // Playback advances on the respawned mpv for a while, then stalls again:
    // stall_ms counts from that later advance, not from the first stall.
    await healthyFor(second, 20)
    second.tickPlaybackTime(1)
    const secondLastAdvanceAt = Date.now()
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    const again = respawns()[1]
    expect(again.attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
    expectStallMsMeasuresSinceLastAdvance(again, secondLastAdvanceAt)
  })
})
