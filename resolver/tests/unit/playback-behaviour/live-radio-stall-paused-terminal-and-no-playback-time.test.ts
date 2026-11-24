/**
 * live-radio stall episodes: a terminal event while paused inside an episode
 * keeps the session paused, /unpause resumes the same station with the
 * episode's consecutive count and its 10-minute ceiling kept; and a mpv that
 * reaches `playing` with no playback-time at all is a stall that feeds the
 * same 5/10/20/30/30 s backoff schedule, never a silent `playing`.
 *
 * Public surface only: the Player's exported functions against the fake mpv.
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
  pausePlayback,
  unpausePlayback,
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

type Terminal = 'exit' | 'idle-active' | 'eof-reached'

function fireTerminal(child: FakeMpvChild, kind: Terminal): void {
  if (kind === 'exit') child.exit(2)
  else child.emitProperty(kind, true)
}

const REASON: Record<Terminal, string> = { exit: 'exited', 'idle-active': 'ended', 'eof-reached': 'ended' }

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

function gaps(list: Span[]): number[] {
  return list.slice(1).map((s, i) => startMs(s) - startMs(list[i]))
}

describe('live-radio stall episode: paused terminal event and no playback-time', () => {
  for (const kind of ['exit', 'idle-active', 'eof-reached'] as Terminal[]) {
    // spec: live-radio/mpv-exits-or-ends-while-paused-inside-a-stall-episode
    it(`${kind} while paused inside a stall episode stays paused, /unpause resumes the station, consecutive and the 10-minute ceiling are kept`, async () => {
      useFakeClock()
      fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
      const { second, stallAt } = await pausedInsideEpisode()

      fireTerminal(second, kind)
      await flushIo()
      expect(getState()).toMatchObject({ state: 'paused', title: 'Radio 4', stationId: 'bbc_radio_fourfm' })
      // Well past every backoff step: no mpv starts while paused.
      await advance(60_000, { stepMs: 500 })
      expect(fakeMpv.children).toHaveLength(2)
      expect(respawns()).toHaveLength(1)
      expect(getState().state).toBe('paused')

      await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'loading', title: 'Radio 4' })
      await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
      await flushIo()
      expect(respawns()[1].attrs).toMatchObject({ reason: REASON[kind], consecutive: 2 })
      expect(fakeMpv.children).toHaveLength(3)
      expect(fakeMpv.latest().url).toBe(LIVE.url)
      expect(fakeMpv.latest().properties.pause).toBe(false)
      expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4', stationId: 'bbc_radio_fourfm' })

      // The ceiling is kept: failing on, the give-up comes 10 minutes after the first stall.
      while (getState().state !== 'error') {
        const before = fakeMpv.children.length
        fakeMpv.latest().exit(2)
        await flushIo()
        if (getState().state === 'error') break
        await advanceUntil(() => fakeMpv.children.length > before, { stepMs: 500, maxMs: 40_000 })
        await flushIo()
      }
      const gaveUpAt = Date.now()
      expect(gaveUpAt - stallAt).toBeGreaterThanOrEqual(TEN_MINUTES_MS)
      expect(gaveUpAt - stallAt).toBeLessThan(TEN_MINUTES_MS + 30_000)
      expect(giveUps()).toHaveLength(1)
      expect(respawns().map((s) => s.attrs.consecutive)).toEqual(respawns().map((_, i) => i + 1))
    })
  }

  // spec: live-radio/playing-without-any-playback-time-is-a-stall
  it('playing with no playback-time is a stall after 10 s and its respawns follow the 5, 10, 20, 30, 30 s backoff', async () => {
    useFakeClock()
    // No mpv ever reports a playback-time, the respawned ones included.
    fakeMpv.defaults({ autoPlay: true })
    await playPlaying(LIVE)
    const playingAt = Date.now()

    await advance(9_500, { stepMs: 100 })
    expect(respawns()).toHaveLength(0)
    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 5_000 })
    expect(startMs(respawns()[0]) - playingAt).toBeGreaterThanOrEqual(10_000)
    expect(startMs(respawns()[0]) - playingAt).toBeLessThanOrEqual(11_000)

    await advanceUntil(() => respawns().length === 6, { stepMs: 100, maxMs: 200_000 })
    await flushIo()
    const list = respawns()
    expect(list.map((s) => s.attrs.consecutive)).toEqual([1, 2, 3, 4, 5, 6])
    expect(list.every((s) => s.attrs.reason === 'stall')).toBe(true)
    const g = gaps(list)
    // A respawned mpv must itself be `playing` for 10 s before its stall is
    // seen, so a step shorter than that window plus the respawn's own start-up
    // shows as the window; the 20 s step and the repeated 30 s cap show exactly.
    const DETECT_FLOOR_MS = 10_000 + 2_500
    for (const [i, step] of [[0, 5_000], [1, 10_000], [2, 20_000], [3, 30_000], [4, 30_000]] as const) {
      expect(g[i]).toBeGreaterThanOrEqual(step)
      expect(g[i]).toBeLessThanOrEqual(Math.max(step, DETECT_FLOOR_MS) + 500)
    }
    expect(g[2]).toBeGreaterThan(g[1])
    expect(g[3]).toBeGreaterThan(g[2])
    expect(fakeMpv.children).toHaveLength(7)

    // Not a silent `playing` indefinitely: the episode gives up at its ceiling.
    await advanceUntil(() => getState().state === 'error', { stepMs: 500, maxMs: TEN_MINUTES_MS + 60_000 })
    expect(getState().error?.message).toMatch(/^Watchdog: playback_stalled_repeatedly /)
    expect(Date.now() - startMs(list[0])).toBeLessThan(TEN_MINUTES_MS + 30_000)
  })
})
