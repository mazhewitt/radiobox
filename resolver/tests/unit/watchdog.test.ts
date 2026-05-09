import { describe, it, expect, beforeEach } from 'vitest'
import {
  evaluateWatchdogTick,
  WATCHDOG_RATE_LIMIT_MS,
  WATCHDOG_MIN_DELTA_S,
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

describe('evaluateWatchdogTick — state machine', () => {
  let tracker: ReturnType<typeof makeTracker>
  beforeEach(() => { tracker = makeTracker() })

  it('records the first sample without firing', () => {
    const r = evaluateWatchdogTick(obs(1000, 0), tracker)
    expect(r.kind).toBe('no-advance-yet')
    expect(tracker.lastAdvancingPlaybackTime).toBe(0)
    expect(tracker.lastAdvanceWallMs).toBe(1000)
  })

  it('returns ok when playback-time advances by >= 0.5s', () => {
    evaluateWatchdogTick(obs(1000, 0), tracker)
    const r = evaluateWatchdogTick(obs(1500, WATCHDOG_MIN_DELTA_S), tracker)
    expect(r.kind).toBe('ok')
    expect(tracker.lastAdvanceWallMs).toBe(1500)
  })

  it('does NOT fire while still inside the stall threshold', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    // Time freezes; only 4s of wall-clock has passed.
    const r = evaluateWatchdogTick(obs(4000, 100.0), tracker)
    expect(r.kind).toBe('no-advance-yet')
  })

  it('fires a respawn after STALL_MS of frozen playback-time', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    const r = evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker)
    expect(r.kind).toBe('respawn')
    if (r.kind === 'respawn') {
      expect(r.stallMs).toBe(STALL_MS)
      expect(r.lastPlaybackTime).toBe(100.0)
      expect(r.consecutive).toBe(1)
    }
    // Recorded under the rate-limit ledger.
    expect(tracker.recentRespawnsByUrl.get(URL)).toEqual([STALL_MS])
    // Anchors reset so the next tick starts a fresh stall window.
    expect(tracker.lastAdvancingPlaybackTime).toBeNull()
    expect(tracker.lastAdvanceWallMs).toBeNull()
  })

  it('a second stall within 30s yields an error transition (no second respawn)', () => {
    // First stall → respawn at t=STALL_MS
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    const respawn = evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker)
    expect(respawn.kind).toBe('respawn')

    // After the respawn the underlying stream came back briefly...
    evaluateWatchdogTick(obs(STALL_MS + 200, 100.0), tracker) // first sample after reset
    evaluateWatchdogTick(obs(STALL_MS + 700, 100.6), tracker) // ok

    // ... then froze again. Second stall lands at t=STALL_MS+700+STALL_MS,
    // which is well inside the 30s window from the first respawn (STALL_MS).
    evaluateWatchdogTick(obs(STALL_MS + 1200, 100.6), tracker) // anchor
    const second = evaluateWatchdogTick(
      obs(STALL_MS + 1200 + STALL_MS, 100.6),
      tracker,
    )
    expect(second.kind).toBe('error')
    if (second.kind === 'error') {
      expect(second.reason).toBe('playback_stalled_repeatedly')
      expect(second.consecutive).toBe(2)
    }
  })

  it('after the rate-limit window expires, a new stall is allowed to respawn again', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker) // respawn at t=6000

    // Jump well past the 30s rate-limit window. Stream is healthy meanwhile.
    const farFuture = WATCHDOG_RATE_LIMIT_MS + 10_000
    evaluateWatchdogTick(obs(farFuture, 200.0), tracker) // re-anchor
    const r = evaluateWatchdogTick(obs(farFuture + STALL_MS, 200.0), tracker)
    expect(r.kind).toBe('respawn')
    if (r.kind === 'respawn') expect(r.consecutive).toBe(1)
  })

  it('skips the check while paused (state !== playing)', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    // playback-time would be frozen for STALL_MS, but state is paused.
    const r = evaluateWatchdogTick(
      obs(STALL_MS, 100.0, { state: 'paused' }),
      tracker,
    )
    expect(r.kind).toBe('paused')
    // And the anchors must NOT be advanced just because we observed a paused tick;
    // otherwise unpause-then-stall would extend the apparent stall window.
    // (Implementation choice: `paused` short-circuits before any bookkeeping.)
    expect(tracker.lastAdvancingPlaybackTime).toBe(100.0)
  })

  it('skips the check when IPC is disconnected', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    const r = evaluateWatchdogTick(
      obs(STALL_MS, 100.0, { ipcConnected: false }),
      tracker,
    )
    expect(r.kind).toBe('ipc-disconnected')
  })

  it('disables itself when stallThresholdMs is 0 (RADIOBOX_PLAYBACK_STALL_MS=0)', () => {
    const r = evaluateWatchdogTick(obs(0, 100.0, { stallThresholdMs: 0 }), tracker)
    expect(r.kind).toBe('disabled')
    // Even after a long pause with frozen pt, still disabled.
    const r2 = evaluateWatchdogTick(obs(STALL_MS, 100.0, { stallThresholdMs: 0 }), tracker)
    expect(r2.kind).toBe('disabled')
  })

  it('reports no-advance-yet when playback-time is still null (loading)', () => {
    const r = evaluateWatchdogTick(obs(0, null), tracker)
    expect(r.kind).toBe('no-advance-yet')
    // Anchors not yet set.
    expect(tracker.lastAdvancingPlaybackTime).toBeNull()
  })
})
