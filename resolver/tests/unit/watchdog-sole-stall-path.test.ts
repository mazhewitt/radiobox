/**
 * Regression test: the watchdog is the sole mid-stream stall detector.
 *
 * Before 2026-05-16 `resolver/src/playback.ts` carried a second, dead
 * stalled-stream branch inside `handlePlaybackTimeChange` that would
 * transition state to `error` with `reason: 'playback_stalled'` after 30s
 * of frozen `playback-time`. The branch was structurally unreachable
 * (the `lastPlaybackTime` anchor was never advanced) and has been deleted.
 *
 * This test locks the post-delete contract in two ways:
 *
 *   (a) It drives `evaluateWatchdogTick` through a stall sequence and asserts
 *       that the watchdog produces `respawn` on the first stall and
 *       `error` with reason `playback_stalled_repeatedly` on a second stall
 *       within the rate-limit window. That is the ONLY stall-class error
 *       contract the resolver is allowed to surface.
 *
 *   (b) It greps the source of `resolver/src/playback.ts` for the bare
 *       string `'playback_stalled'` (without the `_repeatedly` suffix). If
 *       a future change reintroduces a parallel stall detector with that
 *       error message, this test fails.
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, resolve } from 'node:path'
import { describe, it, expect, beforeEach } from 'vitest'
import {
  evaluateWatchdogTick,
  type WatchdogObservation,
} from '../../src/playback.js'

const URL = 'https://example.bbc.co.uk/live/radio4.m3u8'
const STALL_MS = 6000

function makeTracker() {
  return {
    lastAdvancingPlaybackTime: null as number | null,
    lastAdvanceWallMs: null as number | null,
    recentRespawnsByUrl: new Map<string, number[]>(),
  }
}

function obs(now: number, pt: number | null, overrides: Partial<WatchdogObservation> = {}): WatchdogObservation {
  return {
    nowMs: now,
    playbackTime: pt,
    state: 'playing',
    ipcConnected: true,
    contentRefUrl: URL,
    stallThresholdMs: STALL_MS,
    ...overrides,
  }
}

describe('watchdog is the sole mid-stream stall detector', () => {
  let tracker: ReturnType<typeof makeTracker>
  beforeEach(() => { tracker = makeTracker() })

  it('first stall surfaces as a watchdog respawn (NOT a playback_stalled error)', () => {
    // First call: establishes the anchor — no-advance-yet.
    const anchor = evaluateWatchdogTick(obs(0, 100.0), tracker)
    expect(anchor.kind).toBe('no-advance-yet')

    // Second call after STALL_MS with frozen playback-time: respawn.
    const stalled = evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker)
    expect(stalled.kind).toBe('respawn')
    if (stalled.kind === 'respawn') {
      expect(stalled.stallMs).toBe(STALL_MS)
      expect(stalled.lastPlaybackTime).toBe(100.0)
      expect(stalled.consecutive).toBe(1)
    }
    // The decision must NOT be an error of any kind on the first stall —
    // the dead 30s `playback_stalled` branch is gone.
    expect(stalled.kind).not.toBe('error')
  })

  it('a second stall within 30s surfaces as error with reason playback_stalled_repeatedly', () => {
    // First stall sequence → respawn.
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    const respawn = evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker)
    expect(respawn.kind).toBe('respawn')

    // Stream briefly resumes after the respawn, then freezes again well
    // inside the 30s rate-limit window.
    evaluateWatchdogTick(obs(STALL_MS + 200, 100.0), tracker) // re-anchor
    evaluateWatchdogTick(obs(STALL_MS + 700, 100.6), tracker) // ok
    evaluateWatchdogTick(obs(STALL_MS + 1200, 100.6), tracker) // new anchor
    const second = evaluateWatchdogTick(
      obs(STALL_MS + 1200 + STALL_MS, 100.6),
      tracker,
    )

    expect(second.kind).toBe('error')
    if (second.kind === 'error') {
      // The ONLY stall-class error reason the resolver is allowed to surface.
      expect(second.reason).toBe('playback_stalled_repeatedly')
      // Crucially, NOT bare `playback_stalled` — that error message was the
      // dead 30s branch's signature and has been removed.
      expect(second.reason).not.toBe('playback_stalled')
      expect(second.consecutive).toBe(2)
    }
  })

  it('source file does not contain the bare playback_stalled error string', () => {
    // Static grep: ensure `playback.ts` does not contain the substring
    // `playback_stalled` except as part of `playback_stalled_repeatedly`.
    // If a future change reintroduces a parallel detector that emits the
    // bare `playback_stalled` error, this test fails.
    const here = dirname(fileURLToPath(import.meta.url))
    const playbackTsPath = resolve(here, '../../src/playback.ts')
    const source = readFileSync(playbackTsPath, 'utf8')

    // Strip every legitimate occurrence (playback_stalled_repeatedly), then
    // ensure no bare `playback_stalled` substring remains.
    const stripped = source.replace(/playback_stalled_repeatedly/g, '')
    const matches = stripped.match(/playback_stalled/g) ?? []
    expect(matches).toEqual([])
  })
})
