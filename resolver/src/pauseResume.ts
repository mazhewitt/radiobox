// The pause/unpause bodies: the audio-device release-and-restore dance that
// rides on mpv's `pause` property, plus the null-audio short-circuit.
// Extracted verbatim from playback.ts (decompose-oversized-source-files); the
// public `pausePlayback` / `unpausePlayback` entry points stay there and wrap
// these in the playback serial queue.

import {
  currentState,
  nullAudioPlaybackActive,
  transitionTo,
  getState,
  getAudioOut,
  type PlaybackState,
} from './playback.js'
import { sendIpcCommand } from './mpvIpc.js'
import { mpvProcess } from './mpvProcess.js'
import {
  buildPauseIpcCommands,
  buildUnpauseIpcCommands,
} from './mpvArgs.js'
import {
  holdPendingBackoffRespawn,
  releaseHeldBackoffRespawn,
} from './watchdogRespawn.js'
import { spawnedPausedHeld } from './spawnPlayback.js'

// ── Pause intent ─────────────────────────────────────────────────────────────
// openspec/changes/resolver-playback-pause-and-respawn-fixes: introduced by
// row A, shared by rows B, G and H. True from an accepted /pause until the next
// /unpause, /play or /stop: the session was asked to be paused, whatever mpv
// (or the absence of one) reports meanwhile. Resolver-initiated replacements
// (watchdog/backoff respawns, zone reroutes, live-shim swaps) go through
// startPlaybackBody and must read it, never clear it.
// - set: pausePlaybackBody, when it accepts the pause (null audio, a held
//   backoff booking, or pausing a playing mpv). Not set by a /pause during a
//   spawn's `loading` with no booking (today that /pause does nothing).
// - cleared: unpausePlaybackBody (any /unpause); startPlayback and
//   stopPlayback in playback.ts (the public /play and /stop wrappers only).
let pauseIntent = false

/** Is the session paused by request (see "Pause intent" above)? */
export function isPauseIntended(): boolean {
  return pauseIntent
}

/** /play and /stop end the pause intent (called from playback.ts). */
export function clearPauseIntent(): void {
  pauseIntent = false
}

export async function pausePlaybackBody(): Promise<PlaybackState> {
  if (nullAudioPlaybackActive) {
    pauseIntent = true
    transitionTo('paused')
    return getState()
  }

  // Row A (bbc-live-stall-recovery/04): a stall episode's booked backoff
  // respawn (state `loading`, the old mpv possibly gone) is held rather than
  // left to start audio under the voice turn. /unpause re-books it.
  if (holdPendingBackoffRespawn()) {
    pauseIntent = true
    transitionTo('paused')
    return getState()
  }

  if (!mpvProcess || mpvProcess.exitCode !== null) {
    return { state: 'idle' }
  }

  if (currentState.state === 'playing') {
    pauseIntent = true
    const audioOut = getAudioOut()
    const [pauseCommand, releaseCommand] = buildPauseIpcCommands(audioOut)
    await sendIpcCommand({ command: pauseCommand })
    if (releaseCommand) {
      try {
        await sendIpcCommand({ command: releaseCommand })
      } catch {
        // Preserve pause semantics even when mpv refuses to switch devices.
      }
    }
    // State will be updated via property change event
    // Brief wait for the event to arrive
    await new Promise((resolve) => setTimeout(resolve, 200))
  }

  return getState()
}

export async function unpausePlaybackBody(): Promise<PlaybackState> {
  // Row G: a zone reroute's paused respawn still loading is unpaused now, so
  // it plays once it loads. Read before the intent clears.
  const pausedSpawnLoading = currentState.state === 'loading' && spawnedPausedHeld()
  pauseIntent = false
  if (nullAudioPlaybackActive) {
    transitionTo('playing')
    return getState()
  }

  // Row A: a backoff respawn held by /pause is re-booked; `loading` until the
  // respawned mpv reaches `playing`.
  if (releaseHeldBackoffRespawn()) {
    transitionTo('loading')
    return getState()
  }

  if (!mpvProcess || mpvProcess.exitCode !== null) {
    return { state: 'idle' }
  }

  if (currentState.state === 'paused' || pausedSpawnLoading) {
    const audioOut = getAudioOut()
    const [restoreCommand, unpauseCommand] = buildUnpauseIpcCommands(audioOut)
    if (restoreCommand) {
      try {
        await sendIpcCommand({ command: restoreCommand })
      } catch {
        // Fall back to unpausing on the existing device if restore fails.
      }
    }
    await sendIpcCommand({ command: unpauseCommand })
    // State will be updated via property change event
    // Brief wait for the event to arrive
    await new Promise((resolve) => setTimeout(resolve, 200))
  }

  return getState()
}
