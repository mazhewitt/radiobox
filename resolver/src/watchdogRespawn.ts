// Watchdog recovery actions: the kill+settle+respawn body and the
// `resolver.mpv.respawn` span emitters. Extracted verbatim from watchdog.ts
// (decompose-oversized-source-files) so the tick evaluator and the recovery
// side-effects live in separate modules.

import { setTimeout as delay } from 'node:timers/promises'
import { withSpan } from './span.js'
import { playbackSerial } from './serial.js'
import {
  currentContentRef,
  transitionTo,
  getAudioOut,
} from './playback.js'
import { killMpvInternal } from './mpvProcess.js'
import { startPlaybackBody, resumeStartOpts } from './spawnPlayback.js'
import { isLiveRadioHls } from './mpvArgs.js'
import { stopWatchdogTimer, type WatchdogDecision } from './watchdog.js'

// Watchdog respawns on the Pi's C50 ALSA path needed a longer settle than the
// 300 ms used for orchestrator-driven `/play` transitions: the kill races
// against in-flight HLS segment buffers and the dmix slave can still hold the
// hw device when the new mpv tries to open it. 1.5 s consistently dodges the
// exit-code-2 audio-init race on the Pi without making the audible-gap
// noticeably worse than the kill+spawn time itself.
export const WATCHDOG_RESPAWN_SETTLE_MS = 1_500

let watchdogRespawnInFlight: boolean = false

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

export async function performWatchdogRespawn(decision: Extract<WatchdogDecision, { kind: 'respawn' }>): Promise<void> {
  if (!currentContentRef) return
  if (watchdogRespawnInFlight) return
  // §2.3: set the in-flight guard synchronously BEFORE entering the queue so
  // a second watchdog tick observes it true even before the queue admits the body.
  watchdogRespawnInFlight = true
  const ref = currentContentRef
  const attrs: Record<string, unknown> = {
    reason: 'stall',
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
    // If respawn itself failed, surface as error state and let the existing
    // mpv-exit handler / state machine drive recovery.
    transitionTo('error', {
      reason: 'playback_respawn_failed',
      message: `Watchdog respawn failed: ${err instanceof Error ? err.message : String(err)}`,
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
