import { playbackSerial } from './serial.js'
import { endLivingRoomSessionForStop } from './zone.js'
import { startWatchdogTimer, stopWatchdogTimer } from './watchdog.js'
import { sendIpcCommand } from './mpvIpc.js'
import {
  buildPauseIpcCommands,
  buildUnpauseIpcCommands,
} from './mpvArgs.js'
import { seekPlaybackBody, type SeekMode, type SeekResult } from './seek.js'
import { mpvProcess, killMpv } from './mpvProcess.js'
import { startPlaybackBody } from './spawnPlayback.js'
import {
  duckPlaybackBody,
  restorePlaybackBody,
  type DuckResult,
  type RestoreResult,
} from './volume.js'

// ── Types ────────────────────────────────────────────────────────────────────

export type PlaybackStateValue =
  | 'idle'
  | 'loading'
  | 'playing'
  | 'paused'
  | 'stopped'
  | 'error'

export interface PlaybackState {
  state: PlaybackStateValue
  title?: string
  mediaTime?: number
  duration?: number | null
  source?: string // tier1 | tier2 | tier3
  error?: { code: number; message: string }
  startedAt?: string
  /** Canonical BBC station PID (e.g. "bbc_radio_fourfm") when live radio
   *  is playing. Absent for on-demand or non-BBC content. Used by the
   *  orchestrator's restart-for-live path to look up the BBC schedule
   *  and identify the currently-airing programme. */
  stationId?: string
}

export interface ContentRef {
  url: string
  title: string
  source: string
  tier?: string
  cookieRequired?: boolean
  /** Canonical BBC station PID — set by the live-radio resolver path
   *  only. Carried through to PlaybackState so /state can expose it. */
  stationId?: string
}

export interface PlaybackError extends Error {
  reason: string
  code?: number
}

// ── Constants ────────────────────────────────────────────────────────────────

// `pipewire` added by pipewire-airplay-zones (task 3.1): mpv plays to the
// PipeWire graph (--ao=pipewire, no ALSA --audio-device), and the pause/unpause
// device-release IPC fires for it like alsa.
const VALID_AUDIO_OUT = new Set(['alsa', 'pipewire', 'null'])

// ── State ────────────────────────────────────────────────────────────────────

export let currentState: PlaybackState = { state: 'idle' }

// Concurrent /play (or /play + /stop) calls race the `mpvProcess` reference
// and can orphan a mpv child — observed 2026-05-11 on UTM when the
// activations-buffer FIFO test sent 10 concurrent /listen calls. The
// surviving mpv kept streaming after `/stop` returned `state=idle`. Every
// public mutating playback function (start, stop, pause, unpause,
// duck, restore) — and the zone switch — runs through this single queue so
// the kill-then-spawn critical section is atomic and IPC commands cannot race
// a respawn or a zone retarget. The queue lives in ./serial.ts so the zone
// module shares the same mutex without a circular import.
//
// No-reentrancy rule: code already running inside a serialized body MUST
// invoke another op's `*Body` function directly, never the public wrapper —
// re-entering the queue from within the queue deadlocks.

/** Test seam: direct access to the playback serial queue for invariant testing. */
export const __playbackSerialForTests = playbackSerial

export let currentContentRef: ContentRef | null = null
export let nullAudioPlaybackActive = false

/**
 * Module plumbing for the spawn extraction: `currentContentRef` and
 * `nullAudioPlaybackActive` are ESM live bindings, so importing modules can
 * read them but not reassign them. `startPlaybackBody` (./spawnPlayback.ts)
 * publishes both through these setters.
 */
export function setCurrentContentRefInternal(ref: ContentRef | null): void {
  currentContentRef = ref
}

export function setNullAudioPlaybackActive(next: boolean): void {
  nullAudioPlaybackActive = next
}

// ── Validation ───────────────────────────────────────────────────────────────

let validatedAudioOut: string | null = null
let configuredPlaybackDevice: string | null = null

export function validateAudioOut(audioOut: string): string {
  if (!VALID_AUDIO_OUT.has(audioOut)) {
    const err = new Error(
      `Invalid RADIOBOX_AUDIO_OUT value: "${audioOut}". Valid values: ${[...VALID_AUDIO_OUT].join(', ')}`
    )
    err.name = 'InvalidAudioOutError'
    throw err
  }
  return audioOut
}

export function initAudioOut(audioOut: string): void {
  validatedAudioOut = validateAudioOut(audioOut)
}

export function getAudioOut(): string {
  if (!validatedAudioOut) {
    throw new Error('Audio output not initialized. Call initAudioOut() first.')
  }
  return validatedAudioOut
}

export function initPlaybackDevice(device: string | undefined): void {
  const trimmed = (device ?? '').trim()
  configuredPlaybackDevice = trimmed.length > 0 ? trimmed : null
}

export function getPlaybackDevice(): string | null {
  return configuredPlaybackDevice
}

// ── State Machine ────────────────────────────────────────────────────────────

export function transitionTo(newState: PlaybackStateValue, errorInfo?: { reason: string; message: string; code?: number }): void {
  const oldState = currentState.state

  if (newState === 'error' && errorInfo) {
    currentState = {
      ...currentState,
      state: newState,
      error: { code: errorInfo.code ?? -1, message: errorInfo.message },
      title: currentState.title,
      mediaTime: currentState.mediaTime,
      duration: currentState.duration,
      source: currentState.source,
    }
  } else {
    currentState = {
      ...currentState,
      state: newState,
      error: newState === 'error' ? { code: -1, message: 'Unknown error' } : undefined,
    }
  }

  if (newState === 'playing') {
    if (oldState !== 'playing') startWatchdogTimer()
  } else {
    stopWatchdogTimer()
  }
}

/**
 * Test seam: set currentContentRef so performWatchdogRespawn does not
 * short-circuit on `if (!currentContentRef) return`.
 */
export function __setContentRefForTests(ref: ContentRef | null): void {
  currentContentRef = ref
}

// ── Public API ───────────────────────────────────────────────────────────────

export async function startPlayback(
  contentRef: ContentRef,
  audioOut?: string,
): Promise<PlaybackState> {
  return playbackSerial(() => startPlaybackBody(contentRef, audioOut))
}

export async function pausePlayback(): Promise<PlaybackState> {
  return playbackSerial(() => pausePlaybackBody())
}

async function pausePlaybackBody(): Promise<PlaybackState> {
  if (nullAudioPlaybackActive) {
    transitionTo('paused')
    return getState()
  }

  if (!mpvProcess || mpvProcess.exitCode !== null) {
    return { state: 'idle' }
  }

  if (currentState.state === 'playing') {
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

export async function unpausePlayback(): Promise<PlaybackState> {
  return playbackSerial(() => unpausePlaybackBody())
}

async function unpausePlaybackBody(): Promise<PlaybackState> {
  if (nullAudioPlaybackActive) {
    transitionTo('playing')
    return getState()
  }

  if (!mpvProcess || mpvProcess.exitCode !== null) {
    return { state: 'idle' }
  }

  if (currentState.state === 'paused') {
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

export async function duckPlayback(deltaDb: number): Promise<DuckResult> {
  return playbackSerial(() => duckPlaybackBody(deltaDb))
}

export async function restorePlayback(): Promise<RestoreResult> {
  return playbackSerial(() => restorePlaybackBody())
}

/** Test seam: override the current playback state value (e.g. to 'playing') for body-level tests. */
export function __setPlaybackStateForTests(state: PlaybackStateValue): void {
  currentState = { ...currentState, state }
}

export async function stopPlayback(): Promise<PlaybackState> {
  return playbackSerial(() => stopPlaybackBody())
}

async function stopPlaybackBody(): Promise<PlaybackState> {
  if (nullAudioPlaybackActive) {
    setNullAudioPlaybackActive(false)
    transitionTo('idle')
    return getState()
  }

  // When content was on the living room, stopping playback tears the AirPlay
  // session down (restore the Onkyo's input + power it off) per the lifecycle
  // spec. No-op on the kitchen zone or the alsa/null path. We already hold the
  // playback mutex, so this takes none. Best-effort — a sidecar hiccup must not
  // wedge a stop.
  await endLivingRoomSessionForStop().catch(() => {})

  if (!mpvProcess || mpvProcess.exitCode !== null) {
    return { state: 'idle' }
  }

  if (currentState.state === 'playing' || currentState.state === 'paused') {
    await sendIpcCommand({ command: ['stop'] })
    // State will be updated via property change event
    await new Promise((resolve) => setTimeout(resolve, 500))
  }

  await killMpv('SIGTERM')
  transitionTo('idle')
  return getState()
}

export function getState(): PlaybackState {
  return { ...currentState }
}

/**
 * Module plumbing for the live-shim extraction: `currentState` is an ESM live
 * binding, so an importing module can read it but not reassign it. Modules that
 * own part of the playback lifecycle (liveShimReopen) go through this setter.
 */
export function setCurrentStateInternal(next: PlaybackState): void {
  currentState = next
}

// ── Seek ─────────────────────────────────────────────────────────────────────

export async function seekPlayback(
  positionS: number | undefined,
  mode: SeekMode,
  deltaS?: number,
): Promise<SeekResult> {
  return playbackSerial(() => seekPlaybackBody(positionS, mode, deltaS))
}

// ── Host ALSA mixer volume control ────────────────────────────────────────────

export { setHostVolume, setHostVolumeAbsolute, VolumeHostResult } from './hostVolume.js'
