/**
 * content-resolution-service: "Only one mpv process exists at any moment".
 * `pgrep -c mpv` inside the container is 0 or 1, never higher.
 *
 * Offline, the fake mpv stands in for the process table: every spawn is
 * recorded, and at the instant a new mpv is spawned the test counts the
 * earlier children that have not exited. The resolver replaces mpv on several
 * paths (a /play over playing content, a /play over an mpv that ignores
 * SIGTERM, a watchdog stall respawn); across all of them the live count must
 * stay at most 1, and a stop must leave 0.
 */
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, advance, advanceUntil, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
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

const PODCAST: ContentRef = {
  url: 'https://media.example.invalid/podcast/episode.mp3',
  title: 'More or Less',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
}

const alive = (): FakeMpvChild[] => fakeMpv.children.filter((c) => !c.exited)

// The largest number of live mpv children seen, counted at every spawn
// (the spawned child included) and wherever the test samples it.
let maxAlive = 0
function sample(): void {
  maxAlive = Math.max(maxAlive, alive().length)
}

beforeAll(() => {
  initMpvIpcSocketPath(fakeMpv.socketPath)
})

afterEach(async () => {
  await drive(stopPlayback())
  vi.useRealTimers()
  vi.restoreAllMocks()
  fakeMpv.reset()
})

describe('content-resolution-service: at most one mpv process', () => {
  // spec: content-resolution-service/only-one-mpv-process-exists-at-any-moment
  it('replacing, respawning and stopping never leaves more than one mpv alive, and stop leaves none', async () => {
    useFakeClock()
    vi.spyOn(process.stderr, 'write').mockImplementation(() => true)
    initAudioOut('alsa')
    maxAlive = 0
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    fakeMpv.onSpawn(() => sample())

    // First play: one mpv.
    await drive(startPlayback(LIVE))
    await flushIo()
    expect(getState().state).toBe('playing')
    sample()
    expect(alive()).toHaveLength(1)

    // A /play over playing content replaces the mpv.
    await drive(startPlayback(PODCAST))
    await flushIo()
    expect(getState().state).toBe('playing')
    sample()
    expect(fakeMpv.children).toHaveLength(2)
    expect(alive()).toHaveLength(1)

    // An mpv that ignores SIGTERM is still gone (SIGKILL after the grace)
    // before the next one starts.
    fakeMpv.defaults({ autoPlay: true, ignoreSigterm: true, properties: { 'playback-time': 100 } })
    await drive(startPlayback(LIVE))
    await flushIo()
    sample()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    await drive(startPlayback(PODCAST), { stepMs: 100 })
    await flushIo()
    sample()
    expect(fakeMpv.children).toHaveLength(4)
    expect(alive()).toHaveLength(1)

    // A watchdog stall respawn replaces the live mpv.
    await drive(startPlayback(LIVE))
    await flushIo()
    const stalled = fakeMpv.latest()
    for (let i = 0; i < 3; i++) {
      stalled.tickPlaybackTime(1)
      await advance(1_000, { stepMs: 100 })
      sample()
    }
    await advanceUntil(() => fakeMpv.children.length === 6, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    sample()
    expect(stalled.exited).toBe(true)
    expect(alive()).toHaveLength(1)

    // Stop: no mpv left.
    await drive(stopPlayback())
    await flushIo()
    expect(alive()).toHaveLength(0)

    expect(maxAlive).toBe(1)
  })
})
