// mpv stream-volume ducking: the duck/restore bodies and the pre-duck volume
// bookkeeping they share. Extracted verbatim from playback.ts
// (decompose-oversized-source-files); the public `duckPlayback` /
// `restorePlayback` entry points stay there and wrap these bodies in the
// playback serial queue. Host ALSA mixer volume is a different concern and
// lives in ./hostVolume.ts.

import { getEffectiveZone } from './zone.js'
import { sendIpcCommand } from './mpvIpc.js'
import { mpvProcess } from './mpvProcess.js'
import { currentState } from './playback.js'

// voice-timers §4.4 — track current mpv volume so duck/restore can do
// percent math without needing a get_property round-trip. Default 100
// matches mpv's startup default; both stay in sync because the resolver
// is the only thing setting this property.
let currentVolumePercent = 100
let preDuckVolumePercent: number | null = null

/**
 * The attenuated level while a duck is in effect, else null. Every mpv spawn
 * starts at it (a fresh `/play` ends the duck first, see `endDuck`), so a replacement during a chime (watchdog/backoff respawn,
 * live-shim or seek swap) does not come back at full volume under the chime
 * (resolver-playback-pause-and-respawn-fixes row C); `restorePlaybackBody`
 * still ends the duck on whichever mpv is running then.
 */
export function duckedVolumePercent(): number | null {
  return preDuckVolumePercent === null ? null : currentVolumePercent
}

/**
 * A fresh `/play` or a `/stop` ends any duck in effect (row C): the new mpv
 * starts at its default level, so a chime whose `/volume/restore` was lost
 * cannot leave every later stream ducked, and a paired restore that still
 * arrives is a no-op. Resolver-initiated replacements never call this.
 */
export function endDuck(): void {
  if (preDuckVolumePercent === null) return
  currentVolumePercent = preDuckVolumePercent
  preDuckVolumePercent = null
}

/**
 * voice-timers §4.4 — attenuate playback volume by `deltaDb` decibels.
 *
 * Per voice-timers Decision 3 this MUST NOT pause mpv: live HLS segments
 * keep rotating so the listener returns to the same point in the broadcast
 * when the chime ends and `restorePlayback` runs.
 *
 * Idempotency: if a duck is already in flight, the saved pre-duck volume
 * is preserved (a second duck does not save the already-attenuated value).
 *
 * No-op when mpv isn't running — returns the current state with the
 * volume unchanged. The orchestrator's chime sequence still proceeds.
 */
export interface DuckResult {
  ducked: boolean
  previous_volume_percent: number
  current_volume_percent: number
  delta_db: number
  reason?: string
}

export async function duckPlaybackBody(deltaDb: number): Promise<DuckResult> {
  if (!Number.isFinite(deltaDb) || deltaDb <= 0) {
    return {
      ducked: false,
      previous_volume_percent: currentVolumePercent,
      current_volume_percent: currentVolumePercent,
      delta_db: deltaDb,
      reason: 'invalid_delta_db',
    }
  }
  // pipewire-airplay-zones §5.1: ducking only applies when content shares the
  // kitchen speaker with voice feedback. On the living_room zone the chime
  // plays in another room, so duck is a no-op (and leaves preDuckVolumePercent
  // null, so a paired /volume/restore is also a no-op — balanced by design).
  // Resolved atomically here under playbackSerial alongside the zone switch.
  if (getEffectiveZone() === 'living_room') {
    return {
      ducked: false,
      previous_volume_percent: currentVolumePercent,
      current_volume_percent: currentVolumePercent,
      delta_db: deltaDb,
      reason: 'zone_living_room',
    }
  }
  if (!mpvProcess || mpvProcess.exitCode !== null) {
    return {
      ducked: false,
      previous_volume_percent: currentVolumePercent,
      current_volume_percent: currentVolumePercent,
      delta_db: deltaDb,
      reason: 'mpv_not_running',
    }
  }
  if (currentState.state !== 'playing') {
    return {
      ducked: false,
      previous_volume_percent: currentVolumePercent,
      current_volume_percent: currentVolumePercent,
      delta_db: deltaDb,
      reason: `state_${currentState.state}`,
    }
  }

  // Save pre-duck volume only on the first duck of a sequence.
  if (preDuckVolumePercent === null) {
    preDuckVolumePercent = currentVolumePercent
  }
  // dB → percent multiplier. -6 dB ≈ 0.5×; -20 dB ≈ 0.1×.
  const factor = Math.pow(10, -deltaDb / 20)
  const newPercent = Math.max(0, Math.round(preDuckVolumePercent * factor))

  await sendIpcCommand({ command: ['set_property', 'volume', newPercent] })
  const previous = currentVolumePercent
  currentVolumePercent = newPercent
  return {
    ducked: true,
    previous_volume_percent: previous,
    current_volume_percent: newPercent,
    delta_db: deltaDb,
  }
}

export interface RestoreResult {
  restored: boolean
  current_volume_percent: number
  reason?: string
}

export async function restorePlaybackBody(): Promise<RestoreResult> {
  if (preDuckVolumePercent === null) {
    return {
      restored: false,
      current_volume_percent: currentVolumePercent,
      reason: 'no_prior_duck',
    }
  }
  if (!mpvProcess || mpvProcess.exitCode !== null) {
    // Clear our memory so a future duck after a fresh playback starts clean.
    const target = preDuckVolumePercent
    preDuckVolumePercent = null
    currentVolumePercent = target
    return {
      restored: false,
      current_volume_percent: currentVolumePercent,
      reason: 'mpv_not_running',
    }
  }

  const target = preDuckVolumePercent
  await sendIpcCommand({ command: ['set_property', 'volume', target] })
  currentVolumePercent = target
  preDuckVolumePercent = null
  return {
    restored: true,
    current_volume_percent: target,
  }
}

/** Test seam: reset volume bookkeeping. */
export function __resetVolumeStateForTests(): void {
  currentVolumePercent = 100
  preDuckVolumePercent = null
}
