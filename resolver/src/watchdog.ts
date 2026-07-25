// Watchdog subsystem: stall detection over mpv playback-time, the rate-limit
// bookkeeping, and the watchdog tick timer. Extracted verbatim from
// playback.ts (decompose-oversized-source-files); the kill+respawn recovery
// actions and their spans live in ./watchdogRespawn.ts.

import {
  currentState,
  currentContentRef,
  transitionTo,
  type PlaybackStateValue,
} from './playback.js'
import { ipcConnected } from './mpvIpc.js'
import {
  performWatchdogRespawn,
  emitRespawnErrorSpan,
  isWatchdogRespawnInFlight,
  resetWatchdogRespawnInFlight,
} from './watchdogRespawn.js'

// ── Watchdog constants ───────────────────────────────────────────────────────

const DEFAULT_PLAYBACK_STALL_MS = 6_000
const WATCHDOG_TICK_MS = 500
// Per design: at most one respawn per 30s on a given URL. A second stall
// inside that window transitions to `error` instead of looping.
export const WATCHDOG_RATE_LIMIT_MS = 30_000
// "Advance" is defined as ≥ 0.5s of playback-time progress. Below this we
// treat the stream as frozen.
export const WATCHDOG_MIN_DELTA_S = 0.5


// ── Watchdog state ───────────────────────────────────────────────────────────

interface WatchdogTracker {
  // Last playback-time value we observed advancing (and the wall-clock when we
  // observed it). When playback-time stops moving, `lastAdvanceWallMs` is the
  // anchor we measure stall_ms against.
  lastAdvancingPlaybackTime: number | null
  lastAdvanceWallMs: number | null
  // Recent watchdog-driven respawns keyed by ContentRef.url, ordered oldest
  // first. We prune entries older than WATCHDOG_RATE_LIMIT_MS on each check.
  recentRespawnsByUrl: Map<string, number[]>
}

const watchdogTracker: WatchdogTracker = {
  lastAdvancingPlaybackTime: null,
  lastAdvanceWallMs: null,
  recentRespawnsByUrl: new Map(),
}

let watchdogTimer: ReturnType<typeof setInterval> | null = null
let watchdogStallMs: number = DEFAULT_PLAYBACK_STALL_MS

// ── Watchdog: pure evaluator (testable with a fake clock) ────────────────────

export type WatchdogDecision =
  | { kind: 'ok' }
  | { kind: 'no-advance-yet' }
  | { kind: 'paused' }
  | { kind: 'ipc-disconnected' }
  | { kind: 'disabled' }
  | { kind: 'respawn'; stallMs: number; lastPlaybackTime: number; consecutive: number }
  | { kind: 'error'; reason: 'playback_stalled_repeatedly'; stallMs: number; lastPlaybackTime: number; consecutive: number }

export interface WatchdogObservation {
  // Cached playback-time and wall-clock at the moment of the tick.
  playbackTime: number | null
  nowMs: number
  // Resolver-level state at the tick. The watchdog only fires while playing.
  state: PlaybackStateValue
  ipcConnected: boolean
  // ContentRef url is the rate-limit key.
  contentRefUrl: string | null
  // RADIOBOX_PLAYBACK_STALL_MS; 0 disables the watchdog.
  stallThresholdMs: number
}

/**
 * One watchdog tick. Pure: no I/O, no timers — the caller is responsible for
 * actually killing/respawning mpv when this returns 'respawn' or 'error'.
 *
 * Bookkeeping (lastAdvancingPlaybackTime, lastAdvanceWallMs, recentRespawnsByUrl)
 * is mutated on `tracker` so that the same in-memory tracker reflects the
 * decision across ticks. On 'respawn', the timestamp of this tick is appended
 * to recentRespawnsByUrl[contentRefUrl] *before* returning, and the advance
 * anchors are reset so the next tick after the respawn waits a fresh stall
 * window before firing again.
 */
export function evaluateWatchdogTick(
  obs: WatchdogObservation,
  tracker: WatchdogTracker,
): WatchdogDecision {
  if (obs.stallThresholdMs <= 0) return { kind: 'disabled' }
  if (!obs.ipcConnected) return { kind: 'ipc-disconnected' }
  if (obs.state !== 'playing') return { kind: 'paused' }
  if (obs.playbackTime === null) return { kind: 'no-advance-yet' }

  const pt = obs.playbackTime
  const lastPt = tracker.lastAdvancingPlaybackTime
  const lastAdvWall = tracker.lastAdvanceWallMs

  // First tick after entering 'playing' — establish the anchor.
  if (lastPt === null || lastAdvWall === null) {
    tracker.lastAdvancingPlaybackTime = pt
    tracker.lastAdvanceWallMs = obs.nowMs
    return { kind: 'no-advance-yet' }
  }

  if (pt - lastPt >= WATCHDOG_MIN_DELTA_S) {
    tracker.lastAdvancingPlaybackTime = pt
    tracker.lastAdvanceWallMs = obs.nowMs
    return { kind: 'ok' }
  }

  const stallMs = obs.nowMs - lastAdvWall
  if (stallMs < obs.stallThresholdMs) return { kind: 'no-advance-yet' }

  // Stall confirmed. Check the rate limiter.
  const url = obs.contentRefUrl ?? ''
  const recent = tracker.recentRespawnsByUrl.get(url) ?? []
  // Prune older than the rate-limit window.
  const cutoff = obs.nowMs - WATCHDOG_RATE_LIMIT_MS
  const fresh = recent.filter((t) => t >= cutoff)
  // The "consecutive" count includes this stall.
  const consecutive = fresh.length + 1

  if (fresh.length >= 1) {
    // Already respawned within the window: surface as error instead of looping.
    tracker.recentRespawnsByUrl.set(url, fresh)
    return {
      kind: 'error',
      reason: 'playback_stalled_repeatedly',
      stallMs,
      lastPlaybackTime: lastPt,
      consecutive,
    }
  }

  // Permitted respawn: record it and reset advance anchors so the next tick
  // post-respawn waits a fresh stall window.
  fresh.push(obs.nowMs)
  tracker.recentRespawnsByUrl.set(url, fresh)
  tracker.lastAdvancingPlaybackTime = null
  tracker.lastAdvanceWallMs = null

  return {
    kind: 'respawn',
    stallMs,
    lastPlaybackTime: lastPt,
    consecutive,
  }
}

/** Reset bookkeeping when entering or leaving the `playing` state. */
function resetWatchdogAnchors(): void {
  watchdogTracker.lastAdvancingPlaybackTime = null
  watchdogTracker.lastAdvanceWallMs = null
}

/**
 * Test-only: clear the watchdog tracker between cases. The respawn ledger is
 * keyed by URL and persists across sessions in real use, but tests want a
 * clean slate. Not part of the public API surface.
 */
export function __resetWatchdogStateForTests(): void {
  resetWatchdogAnchors()
  watchdogTracker.recentRespawnsByUrl.clear()
  resetWatchdogRespawnInFlight()
}

/** Read the env-configurable threshold. Centralised so tests can override. */
function readStallThresholdMs(): number {
  const raw = process.env.RADIOBOX_PLAYBACK_STALL_MS
  if (raw === undefined) return DEFAULT_PLAYBACK_STALL_MS
  const parsed = Number(raw)
  if (!Number.isFinite(parsed) || parsed < 0) return DEFAULT_PLAYBACK_STALL_MS
  return Math.floor(parsed)
}

function watchdogTick(): void {
  // Don't double-fire while a respawn is mid-flight.
  if (isWatchdogRespawnInFlight()) return
  const obs: WatchdogObservation = {
    playbackTime: typeof currentState.mediaTime === 'number' ? currentState.mediaTime : null,
    nowMs: Date.now(),
    state: currentState.state,
    ipcConnected,
    contentRefUrl: currentContentRef?.url ?? null,
    stallThresholdMs: watchdogStallMs,
  }
  const decision = evaluateWatchdogTick(obs, watchdogTracker)
  if (decision.kind === 'respawn') {
    void performWatchdogRespawn(decision)
    return
  }
  if (decision.kind === 'error') {
    emitRespawnErrorSpan(decision)
    transitionTo('error', {
      reason: 'playback_stalled_repeatedly',
      message: `Watchdog: playback_stalled_repeatedly (stall_ms=${decision.stallMs}, consecutive=${decision.consecutive})`,
    })
  }
}

export function startWatchdogTimer(): void {
  stopWatchdogTimer()
  watchdogStallMs = readStallThresholdMs()
  if (watchdogStallMs <= 0) return
  resetWatchdogAnchors()
  watchdogTimer = setInterval(watchdogTick, WATCHDOG_TICK_MS)
  // Don't keep the event loop alive on this timer alone (Fastify is the anchor).
  if (typeof watchdogTimer === 'object' && watchdogTimer && typeof (watchdogTimer as any).unref === 'function') {
    ;(watchdogTimer as any).unref()
  }
}

export function stopWatchdogTimer(): void {
  if (watchdogTimer) {
    clearInterval(watchdogTimer)
    watchdogTimer = null
  }
}
