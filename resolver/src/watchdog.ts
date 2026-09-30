// Watchdog subsystem: stall detection over mpv playback-time, the per-episode
// respawn backoff schedule (WATCHDOG_BACKOFF_MS), and the watchdog tick timer.
// Originally split out of playback.ts (decompose-oversized-source-files) and
// since evolved; the kill+respawn recovery actions and their spans live in
// ./watchdogRespawn.ts.

import {
  currentState,
  transitionTo,
  type PlaybackStateValue,
} from './playback.js'
import { ipcConnected } from './mpvIpc.js'
import {
  performWatchdogRespawn,
  emitRespawnErrorSpan,
  isWatchdogRespawnInFlight,
  resetWatchdogRespawnInFlight,
  cancelPendingBackoffRespawn,
  restartEpisodeAtBookedRespawn,
} from './watchdogRespawn.js'
import { lastSpawnStartSeconds } from './spawnPlayback.js'

// ── Watchdog constants ───────────────────────────────────────────────────────

const DEFAULT_PLAYBACK_STALL_MS = 6_000
const WATCHDOG_TICK_MS = 500
// Retry schedule (bbc-live-stall-recovery/01, decided 2026-09-23): the first
// respawn fires on stall detection; each later respawn waits at least the
// next step after the previous respawn (the last step repeats) while the
// stall persists. Playback advancing, a /stop, a fresh /play or an accepted
// user /seek ends the stall episode; a stream swap the resolver makes itself
// (the live-shim auto-swap and its EOF retry) and a zone reroute keep it.
export const WATCHDOG_BACKOFF_MS: readonly number[] = [5_000, 10_000, 20_000, 30_000]
// Give up (`error` / playback_stalled_repeatedly) this long after the first
// stall of an episode.
export const WATCHDOG_RETRY_CEILING_MS = 600_000
// `playing` with no playback-time this long after entering `playing` is a
// stall (same budget as first_playing's no_playback_time_advance timeout).
export const WATCHDOG_NO_PLAYBACK_TIME_MS = 10_000
// "Advance" is defined as ≥ 0.5s of playback-time progress. Below this we
// treat the stream as frozen.
export const WATCHDOG_MIN_DELTA_S = 0.5


// ── Watchdog state ───────────────────────────────────────────────────────────

interface StallEpisode {
  firstStallMs: number
  lastRespawnMs: number
  // Respawns made so far in this episode.
  attempts: number
  // Last playback-time seen before the episode's stalls, carried into
  // respawns decided while mpv reports no playback-time at all.
  lastPlaybackTime: number
}

export interface WatchdogTracker {
  // Last playback-time value we observed advancing (and the wall-clock when we
  // observed it). When playback-time stops moving, `lastAdvanceWallMs` is the
  // anchor we measure stall_ms against.
  lastAdvancingPlaybackTime: number | null
  lastAdvanceWallMs: number | null
  // Wall-clock of the first `playing` tick since (re)entering `playing`; the
  // anchor for the no-playback-time bound.
  playingSinceMs: number | null
  // The current stall episode (respawn ledger), or null while healthy.
  stallEpisode: StallEpisode | null
}

const watchdogTracker: WatchdogTracker = {
  lastAdvancingPlaybackTime: null,
  lastAdvanceWallMs: null,
  playingSinceMs: null,
  stallEpisode: null,
}

let watchdogTimer: ReturnType<typeof setInterval> | null = null
let watchdogStallMs: number = DEFAULT_PLAYBACK_STALL_MS

// ── Watchdog: pure evaluator (testable with a fake clock) ────────────────────

export type WatchdogDecision =
  | { kind: 'ok' }
  | { kind: 'no-advance-yet' }
  | { kind: 'backoff' }
  | { kind: 'paused' }
  | { kind: 'ipc-disconnected' }
  | { kind: 'disabled' }
  // `reason` is the span's attrs.reason; absent means "stall".
  | { kind: 'respawn'; stallMs: number; lastPlaybackTime: number; consecutive: number; reason?: string }
  | { kind: 'error'; reason: 'playback_stalled_repeatedly'; stallMs: number; lastPlaybackTime: number; consecutive: number; attempts: number }

export interface WatchdogObservation {
  // Cached playback-time and wall-clock at the moment of the tick.
  playbackTime: number | null
  nowMs: number
  // Resolver-level state at the tick. The watchdog only fires while playing.
  state: PlaybackStateValue
  ipcConnected: boolean
  // RADIOBOX_PLAYBACK_STALL_MS; 0 disables the watchdog.
  stallThresholdMs: number
  // The --start position the current mpv was spawned with, if any: the resume
  // position of last resort when no playback-time was ever reported.
  spawnStartSeconds?: number | null
}

/**
 * One watchdog tick. Pure: no I/O, no timers — the caller is responsible for
 * actually killing/respawning mpv when this returns 'respawn' or 'error'.
 *
 * Bookkeeping (advance anchors, playingSinceMs, stallEpisode) is mutated on
 * `tracker` so that the same in-memory tracker reflects the decision across
 * ticks. A stall is either STALL_MS of frozen playback-time or
 * WATCHDOG_NO_PLAYBACK_TIME_MS of `playing` with no playback-time at all. The
 * first stall of an episode respawns at once; later ones wait out
 * WATCHDOG_BACKOFF_MS since the previous respawn ('backoff'); once
 * WATCHDOG_RETRY_CEILING_MS has passed since the first stall the result is
 * 'error'. On 'respawn' the anchors are reset so the next tick after the
 * respawn waits a fresh stall window before firing again.
 */
export function evaluateWatchdogTick(
  obs: WatchdogObservation,
  tracker: WatchdogTracker,
): WatchdogDecision {
  if (obs.stallThresholdMs <= 0) return { kind: 'disabled' }
  if (!obs.ipcConnected) return { kind: 'ipc-disconnected' }
  if (obs.state !== 'playing') return { kind: 'paused' }

  if (tracker.playingSinceMs === null) tracker.playingSinceMs = obs.nowMs

  if (obs.playbackTime === null) {
    const sincePlaying = obs.nowMs - tracker.playingSinceMs
    if (sincePlaying < WATCHDOG_NO_PLAYBACK_TIME_MS) return { kind: 'no-advance-yet' }
    const lastPt =
      tracker.stallEpisode?.lastPlaybackTime ?? tracker.lastAdvancingPlaybackTime ?? obs.spawnStartSeconds ?? 0
    return onStall(obs, tracker, sincePlaying, lastPt)
  }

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
    // Playback is back: the stall episode is over.
    tracker.stallEpisode = null
    return { kind: 'ok' }
  }

  const stallMs = obs.nowMs - lastAdvWall
  if (stallMs < obs.stallThresholdMs) return { kind: 'no-advance-yet' }

  return onStall(obs, tracker, stallMs, lastPt)
}

/** A confirmed stall: respawn now, wait out the backoff, or give up at the ceiling. */
function onStall(
  obs: WatchdogObservation,
  tracker: WatchdogTracker,
  stallMs: number,
  lastPt: number,
): WatchdogDecision {
  const episode = tracker.stallEpisode
  if (episode) {
    if (obs.nowMs - episode.firstStallMs >= WATCHDOG_RETRY_CEILING_MS) {
      return {
        kind: 'error',
        reason: 'playback_stalled_repeatedly',
        stallMs,
        lastPlaybackTime: lastPt,
        // The "consecutive" count includes this stall.
        consecutive: episode.attempts + 1,
        attempts: episode.attempts,
      }
    }
    const step = WATCHDOG_BACKOFF_MS[Math.min(episode.attempts - 1, WATCHDOG_BACKOFF_MS.length - 1)]
    if (obs.nowMs - episode.lastRespawnMs < step) return { kind: 'backoff' }
    episode.attempts += 1
    episode.lastRespawnMs = obs.nowMs
  } else {
    tracker.stallEpisode = {
      firstStallMs: obs.nowMs,
      lastRespawnMs: obs.nowMs,
      attempts: 1,
      lastPlaybackTime: lastPt,
    }
  }

  // Reset anchors so the next tick post-respawn waits a fresh stall window.
  tracker.lastAdvancingPlaybackTime = null
  tracker.lastAdvanceWallMs = null
  tracker.playingSinceMs = null

  return {
    kind: 'respawn',
    stallMs,
    lastPlaybackTime: lastPt,
    consecutive: tracker.stallEpisode!.attempts,
  }
}

export type TerminalDuringEpisodeDecision =
  | { kind: 'none' }
  | { kind: 'respawn-after'; delayMs: number; stallMs: number; lastPlaybackTime: number; consecutive: number }
  | Extract<WatchdogDecision, { kind: 'error' }>

/**
 * A terminal playback outcome (mpv exited, stream ended, spawn timed out,
 * respawn threw) arrived. Pure. With no open stall episode the caller
 * keeps its usual terminal behaviour ('none'). Inside an open episode
 * and under the ceiling, the outcome is one more failed attempt: the next
 * respawn is booked at the next backoff step after the previous respawn
 * (recorded on the episode now) and 'respawn-after' says how long to wait.
 * At the ceiling the result is the same 'error' the tick would give —
 * unless `holdPastCeiling` (a paused session, whose respawn is held until
 * /unpause): then it is one more attempt, and the ceiling applies to the next
 * failure after the pause, as for a paused playing stream.
 */
export function evaluateTerminalDuringEpisode(
  tracker: WatchdogTracker,
  nowMs: number,
  opts: { holdPastCeiling?: boolean } = {},
): TerminalDuringEpisodeDecision {
  const episode = tracker.stallEpisode
  if (!episode) return { kind: 'none' }
  const stallMs = nowMs - episode.firstStallMs
  if (stallMs >= WATCHDOG_RETRY_CEILING_MS && !opts.holdPastCeiling) {
    return {
      kind: 'error',
      reason: 'playback_stalled_repeatedly',
      stallMs,
      lastPlaybackTime: episode.lastPlaybackTime,
      consecutive: episode.attempts + 1,
      attempts: episode.attempts,
    }
  }
  const step = WATCHDOG_BACKOFF_MS[Math.min(episode.attempts - 1, WATCHDOG_BACKOFF_MS.length - 1)]
  const delayMs = Math.max(0, episode.lastRespawnMs + step - nowMs)
  episode.attempts += 1
  episode.lastRespawnMs = nowMs + delayMs
  return {
    kind: 'respawn-after',
    delayMs,
    stallMs,
    lastPlaybackTime: episode.lastPlaybackTime,
    consecutive: episode.attempts,
  }
}

/** The `/state` error message for a give-up; shared by the tick and the terminal-outcome path. */
export function stalledRepeatedlyMessage(decision: Extract<WatchdogDecision, { kind: 'error' }>): string {
  return `Watchdog: playback_stalled_repeatedly (stall_ms=${decision.stallMs}, consecutive=${decision.consecutive})`
}

/** Reset bookkeeping when entering or leaving the `playing` state. */
function resetWatchdogAnchors(): void {
  watchdogTracker.lastAdvancingPlaybackTime = null
  watchdogTracker.lastAdvanceWallMs = null
  watchdogTracker.playingSinceMs = null
}

/**
 * End the current stall episode (the respawn ledger) and cancel any booked
 * backoff respawn. Called on user intent — a fresh /play, a stop, or a user
 * /seek's rewind swap from the master (liveShimReopen.ts) — never by
 * the watchdog's own respawn, which re-enters startPlaybackBody directly and
 * must keep the episode. A pause does not end it: the orchestrator pauses on
 * every wake, and the tick does not evaluate while paused anyway.
 */
export function resetWatchdogLedger(): void {
  watchdogTracker.stallEpisode = null
  cancelPendingBackoffRespawn()
}

/**
 * An accepted user /seek is a fresh attempt: it ends the stall episode, as a
 * fresh /play does (rows F and I of resolver-playback-pause-and-respawn-fixes).
 * The resolver's own swaps never call this, so they keep the episode. A
 * backoff respawn still booked means the seek reached no playing stream: that
 * respawn stays and opens the fresh episode (restartEpisodeAtBookedRespawn).
 */
export function endStallEpisodeForUserSeek(): void {
  if (restartEpisodeAtBookedRespawn(Date.now())) return
  watchdogTracker.stallEpisode = null
}

/** The module's live tracker (for the terminal-outcome path in ./watchdogRespawn.ts). */
export function getWatchdogTracker(): WatchdogTracker {
  return watchdogTracker
}

/**
 * Test-only: clear the watchdog tracker between cases. Not part of the public
 * API surface.
 */
export function __resetWatchdogStateForTests(): void {
  resetWatchdogAnchors()
  resetWatchdogLedger()
  resetWatchdogRespawnInFlight()
}

/** Test-only: the module's live tracker. */
export function __getWatchdogTrackerForTests(): WatchdogTracker {
  return watchdogTracker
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
    stallThresholdMs: watchdogStallMs,
    spawnStartSeconds: lastSpawnStartSeconds(),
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
      message: stalledRepeatedlyMessage(decision),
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
