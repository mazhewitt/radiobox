// Watchdog recovery actions: the kill+settle+respawn body and the
// `resolver.mpv.respawn` span emitters. Originally split out of watchdog.ts
// (decompose-oversized-source-files) and since evolved, so the tick evaluator
// and the recovery side-effects live in separate modules.

import { setTimeout as delay } from 'node:timers/promises'
import { withSpan } from './span.js'
import { playbackSerial } from './serial.js'
import {
  currentContentRef,
  currentState,
  transitionTo,
  getAudioOut,
} from './playback.js'
import { killMpvInternal, mpvProcess } from './mpvProcess.js'
import { startPlaybackBody, resumeStartOpts, clearSpawnTimeout } from './spawnPlayback.js'
import { isLiveRadioHls } from './mpvArgs.js'
import {
  stopWatchdogTimer,
  evaluateTerminalDuringEpisode,
  getWatchdogTracker,
  stalledRepeatedlyMessage,
  type WatchdogDecision,
} from './watchdog.js'
import { errorMessage } from './fetchUtil.js'
import { isPauseIntended } from './pauseResume.js'

// Watchdog respawns on the Pi's C50 ALSA path needed a longer settle than the
// 300 ms used for orchestrator-driven `/play` transitions: the kill races
// against in-flight HLS segment buffers and the dmix slave can still hold the
// hw device when the new mpv tries to open it. 1.5 s consistently dodges the
// exit-code-2 audio-init race on the Pi without making the audible-gap
// noticeably worse than the kill+spawn time itself.
export const WATCHDOG_RESPAWN_SETTLE_MS = 1_500

let watchdogRespawnInFlight: boolean = false
// A backoff respawn booked by handleTerminalDuringEpisode, not yet fired.
let pendingBackoffRespawn: ReturnType<typeof setTimeout> | null = null
type BookedRespawn = { decision: Extract<WatchdogDecision, { kind: 'respawn' }>; dueMs: number }
// What the pending timer will run, and when (kept so a /pause can hold it).
let pendingBackoffBooking: BookedRespawn | null = null
// A booked respawn held by a /pause (row A of resolver-playback-pause-and-
// respawn-fixes, bbc-live-stall-recovery/04): nothing spawns until /unpause
// re-books it. A /stop or a fresh /play drops it (cancelPendingBackoffRespawn).
let heldBackoffRespawn: BookedRespawn | null = null
// A booked respawn whose timer fired, until the playback queue admits it
// (a user /seek ahead of it in the queue still finds it booked, rows F, I).
let queuedBackoffBooking: BookedRespawn | null = null

/** Read the in-flight guard (owned by this module, observed by the tick). */
export function isWatchdogRespawnInFlight(): boolean {
  return watchdogRespawnInFlight
}

/** Clear the in-flight guard — used by the watchdog test reset seam. */
export function resetWatchdogRespawnInFlight(): void {
  watchdogRespawnInFlight = false
}

/**
 * Determine the live-radio station name for span labelling, if knowable.
 * The orchestrator already passes the station via ContentRef.title for live
 * radio, but we only emit it when the URL is the live-radio HLS path.
 */
function watchdogStationLabel(): string | undefined {
  if (currentContentRef && isLiveRadioHls(currentContentRef)) {
    return currentContentRef.title
  }
  return undefined
}

async function emitRespawnSpan(attrs: Record<string, unknown>, fn: () => Promise<void>): Promise<void> {
  await withSpan('resolver.mpv.respawn', attrs, fn)
}

export async function performWatchdogRespawn(
  decision: Extract<WatchdogDecision, { kind: 'respawn' }>,
  opts: { requireOpenEpisode?: boolean } = {},
): Promise<void> {
  if (!currentContentRef) return
  if (watchdogRespawnInFlight) return
  // §2.3: set the in-flight guard synchronously BEFORE entering the queue so
  // a second watchdog tick observes it true even before the queue admits the body.
  watchdogRespawnInFlight = true
  const ref = currentContentRef
  // The mpv this respawn was decided for (for a booked one, the failed mpv or none).
  const replacing = mpvProcess
  const attrs: Record<string, unknown> = {
    reason: decision.reason ?? 'stall',
    stall_ms: decision.stallMs,
    last_playback_time: decision.lastPlaybackTime,
    consecutive: decision.consecutive,
    url_tier: ref.tier ?? ref.source,
  }
  const station = watchdogStationLabel()
  if (station) attrs.station = station

  // §2.2: route the entire kill→settle→respawn sequence through playbackSerial
  // as one atomic body so no queued mutator (duckPlayback, pausePlayback, etc.)
  // can be mid-sendIpcCommand when we kill mpvProcess.
  try {
    await playbackSerial(async () => {
      queuedBackoffBooking = null
      // A booked backoff respawn is void once the user stopped, played
      // something (or the same thing) afresh, or the content changed.
      if (opts.requireOpenEpisode) {
        const episode = getWatchdogTracker().stallEpisode
        if (!episode || currentContentRef !== ref) return
      }
      // Row E: another replacement (a zone reroute, a seek swap) ran while
      // this one waited for the queue; it must not replace the fresher mpv
      // while that mpv lives. A dead one it still replaces (recovery), unless
      // the session was stopped meanwhile.
      if (mpvProcess !== replacing) {
        const fresherAlive = mpvProcess !== null && mpvProcess.exitCode === null
        const stopped = currentState.state === 'idle' || currentState.state === 'stopped'
        if (fresherAlive || stopped) {
          uncountSupersededRespawn(decision.consecutive, Date.now())
          return
        }
      }
      // A user /seek may have restarted the ledger while this waited (rows F, I).
      attrs.consecutive = decision.consecutive
      await emitRespawnSpan(attrs, async () => {
        stopWatchdogTimer()
        // Use killMpvInternal (no-queue) because we're already inside the queue.
        await killMpvInternal('SIGTERM')
        await delay(WATCHDOG_RESPAWN_SETTLE_MS)
        // Call startPlaybackBody directly (no-queue) — re-entering via startPlayback
        // would deadlock. On-demand content resumes at the stalled position
        // (`--start=<s>`, as a zone switch does); live radio rejoins the edge.
        await startPlaybackBody(ref, getAudioOut(), resumeStartOpts(ref, decision.lastPlaybackTime))
      })
    })
  } catch (err) {
    // Inside an open stall episode a failed respawn is one more failed
    // attempt: book the next one. Otherwise surface as error state and let
    // the existing mpv-exit handler / state machine drive recovery.
    watchdogRespawnInFlight = false
    if (handleTerminalDuringEpisode('respawn_failed')) return
    transitionTo('error', {
      reason: 'playback_respawn_failed',
      message: `Watchdog respawn failed: ${errorMessage(err)}`,
    })
  } finally {
    // §2.3: reset the guard after the queue body resolves.
    watchdogRespawnInFlight = false
  }
}

export function emitRespawnErrorSpan(decision: Extract<WatchdogDecision, { kind: 'error' }>): void {
  if (!currentContentRef) return
  const ref = currentContentRef
  const attrs: Record<string, unknown> = {
    reason: decision.reason,
    stall_ms: decision.stallMs,
    last_playback_time: decision.lastPlaybackTime,
    consecutive: decision.consecutive,
    attempts: decision.attempts,
    url_tier: ref.tier ?? ref.source,
  }
  const station = watchdogStationLabel()
  if (station) attrs.station = station
  // Fire-and-forget: span emission is synchronous (logs once on completion of
  // the awaited fn). We don't need the span result — just the side-effect.
  void withSpan('resolver.mpv.respawn', attrs, async () => {})
}

/**
 * Test seam: direct access to performWatchdogRespawn for concurrency tests.
 * Not part of the public API surface.
 */
export const __performWatchdogRespawnForTests = (
  decision: Extract<WatchdogDecision, { kind: 'respawn' }>,
): Promise<void> => performWatchdogRespawn(decision)

/**
 * A terminal playback outcome arrived (`reason` is the span reason:
 * "exited", "ended", "failed_to_start", "respawn_failed"). Returns true when
 * it was absorbed into an open stall episode — a backoff respawn is booked
 * (state `loading` meanwhile; held with state `paused` while the session is
 * paused by request, even past the ceiling, row B) or, at the ceiling, the
 * episode ended in
 * `error / playback_stalled_repeatedly` — so the caller must NOT apply its
 * own terminal transition. Returns false with no content or no open
 * episode, or while a watchdog respawn is itself killing mpv.
 */
export function handleTerminalDuringEpisode(reason: string): boolean {
  if (watchdogRespawnInFlight) return false
  // Already booked: a duplicate signal (exit after idle, exit after the
  // spawn-timeout kill) for the same failed attempt.
  if (pendingBackoffRespawn || heldBackoffRespawn) return true
  if (!currentContentRef) return false
  // Paused by request AND paused now: a stale intent (a replacement that
  // started the session playing) must not hold recovery.
  const paused = isPauseIntended() && currentState.state === 'paused'
  const d = evaluateTerminalDuringEpisode(getWatchdogTracker(), Date.now(), { holdPastCeiling: paused })
  if (d.kind === 'none') return false
  if (d.kind === 'error') {
    emitRespawnErrorSpan(d)
    transitionTo('error', { reason: 'playback_stalled_repeatedly', message: stalledRepeatedlyMessage(d) })
    return true
  }
  clearSpawnTimeout()
  const decision: Extract<WatchdogDecision, { kind: 'respawn' }> = {
    kind: 'respawn',
    stallMs: d.stallMs,
    lastPlaybackTime: d.lastPlaybackTime,
    consecutive: d.consecutive,
    reason,
  }
  const booking: BookedRespawn = { decision, dueMs: Date.now() + d.delayMs }
  // Row B (finding c1): paused, so the attempt is recorded but its respawn is
  // held, as a /pause holds a booked one; /unpause re-books it (past the
  // ceiling too: the give-up comes at the next failure after the pause).
  if (paused) {
    heldBackoffRespawn = booking
    transitionTo('paused')
    return true
  }
  transitionTo('loading')
  bookBackoffRespawn(booking)
  return true
}

function bookBackoffRespawn(booking: BookedRespawn): void {
  pendingBackoffBooking = booking
  pendingBackoffRespawn = setTimeout(() => {
    pendingBackoffRespawn = null
    pendingBackoffBooking = null
    queuedBackoffBooking = booking
    void performWatchdogRespawn(booking.decision, { requireOpenEpisode: true }).finally(() => {
      // Returned without entering the queue (no content, a respawn in flight).
      if (queuedBackoffBooking === booking) queuedBackoffBooking = null
    })
  }, Math.max(0, booking.dueMs - Date.now()))
  if (typeof (pendingBackoffRespawn as any).unref === 'function') (pendingBackoffRespawn as any).unref()
}

/**
 * /pause while a backoff respawn is booked: hold it, so no mpv starts while
 * the session is paused. True when a booking is held (now or already).
 */
export function holdPendingBackoffRespawn(): boolean {
  if (pendingBackoffRespawn && pendingBackoffBooking) {
    clearTimeout(pendingBackoffRespawn)
    pendingBackoffRespawn = null
    heldBackoffRespawn = pendingBackoffBooking
    pendingBackoffBooking = null
  }
  return heldBackoffRespawn !== null
}

/**
 * /unpause: re-book a held respawn at its original due time, or at once when
 * that has passed. The episode recorded the booked attempt's time as its last
 * respawn; a late fire moves that to now, so the next backoff step counts from
 * the respawn that actually runs. False when nothing was held.
 */
export function releaseHeldBackoffRespawn(): boolean {
  const booking = heldBackoffRespawn
  if (!booking) return false
  heldBackoffRespawn = null
  const now = Date.now()
  if (booking.dueMs < now) {
    const episode = getWatchdogTracker().stallEpisode
    if (episode) episode.lastRespawnMs = now
  }
  bookBackoffRespawn(booking)
  return true
}

/**
 * A respawn another replacement superseded never ran and emits no span, so
 * it is not an attempt of the stall episode (row E): take it off the ledger,
 * so the next respawn's `consecutive` follows the last span emitted. An
 * episode that only this respawn opened ends. The next backoff step counts
 * from the replacement that did run (no later than `nowMs`).
 */
function uncountSupersededRespawn(consecutive: number, nowMs: number): void {
  const tracker = getWatchdogTracker()
  const episode = tracker.stallEpisode
  if (!episode || episode.attempts !== consecutive) return
  if (episode.attempts <= 1) {
    tracker.stallEpisode = null
    return
  }
  episode.attempts -= 1
  episode.lastRespawnMs = Math.min(episode.lastRespawnMs, nowMs)
}

/**
 * A new mpv is being spawned (startPlaybackBody: a seek swap, a zone reroute,
 * the live-shim swaps): it supersedes a booked or /pause-held backoff respawn
 * (rows A, E). Left in place, the booking would replace it, or swallow its
 * exit as a duplicate of the booked attempt. The booking is not counted.
 */
export function supersedePendingBackoffRespawn(): void {
  const booking = pendingBackoffBooking ?? heldBackoffRespawn
  if (booking) uncountSupersededRespawn(booking.decision.consecutive, Date.now())
  cancelPendingBackoffRespawn()
}

/**
 * An accepted user /seek resets the stall ledger (rows F, I). While a backoff
 * respawn is booked, held by a /pause, or fired and still waiting for the
 * queue, the seek reached no playing stream (the failed attempt's mpv is gone
 * or at its end), and that respawn is the recovery: it stays, as the first
 * attempt of a fresh episode (`consecutive` 1, a fresh 10-minute ceiling),
 * due at once like a fresh episode's first respawn. False when none is booked.
 */
export function restartEpisodeAtBookedRespawn(nowMs: number): boolean {
  const booking = pendingBackoffBooking ?? heldBackoffRespawn ?? queuedBackoffBooking
  if (!booking) return false
  getWatchdogTracker().stallEpisode = {
    firstStallMs: nowMs,
    lastRespawnMs: nowMs,
    attempts: 1,
    lastPlaybackTime: booking.decision.lastPlaybackTime,
  }
  booking.decision.consecutive = 1
  booking.dueMs = nowMs
  if (pendingBackoffRespawn && booking === pendingBackoffBooking) {
    clearTimeout(pendingBackoffRespawn)
    bookBackoffRespawn(booking)
  }
  return true
}

/**
 * A user /seek while a backoff respawn is booked, held by a /pause, or fired
 * and still waiting for the queue: the seek reaches no playing stream, and
 * that respawn is what plays next (rows F, I keep it as the recovery). So it
 * starts at the seek's target instead of the stall point (row H with rows A
 * and F: the voice seek's /unpause then plays from the new position).
 * `target` maps the booked start position to the new one. Returns the new
 * position, or null when no respawn is booked.
 */
export function seekBookedRespawn(target: (bookedS: number) => number): number | null {
  const booking = pendingBackoffBooking ?? heldBackoffRespawn ?? queuedBackoffBooking
  if (!booking) return null
  booking.decision.lastPlaybackTime = target(booking.decision.lastPlaybackTime)
  return booking.decision.lastPlaybackTime
}

/**
 * Cancel a booked (or paused-held) backoff respawn: a user stop / fresh play
 * (the ledger ends too), a test reset, or a spawn that supersedes it
 * (supersedePendingBackoffRespawn).
 */
export function cancelPendingBackoffRespawn(): void {
  if (pendingBackoffRespawn) {
    clearTimeout(pendingBackoffRespawn)
    pendingBackoffRespawn = null
  }
  pendingBackoffBooking = null
  heldBackoffRespawn = null
  queuedBackoffBooking = null
}

/** Test seam: is a backoff respawn booked? */
export const __hasPendingBackoffRespawnForTests = (): boolean => pendingBackoffRespawn !== null
