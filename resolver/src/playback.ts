import { spawn } from 'node:child_process'
import { setTimeout as delay } from 'node:timers/promises'
import { performance } from 'node:perf_hooks'
import { getCookieHeader } from './cookieJar.js'
import { withSpan } from './span.js'
import { playbackSerial } from './serial.js'
import { endLivingRoomSessionForStop, activePlaybackSink } from './zone.js'
import { startWatchdogTimer, stopWatchdogTimer } from './watchdog.js'
import {
  cleanupIpc,
  connectIpc,
  subscribeToProperties,
  attachIpcMessageHandlers,
  sendIpcCommand,
  getMpvProperty,
} from './mpvIpc.js'
import {
  buildMpvArgs,
  buildPauseIpcCommands,
  buildUnpauseIpcCommands,
  shouldAttachCookieHeader,
  isLiveRadioHls,
} from './mpvArgs.js'
import { seekPlaybackBody, type SeekMode, type SeekResult } from './seek.js'
import {
  mpvProcess,
  setMpvProcessInternal,
  killMpv,
  killMpvInternal,
  attachMpvOutputCapture,
} from './mpvProcess.js'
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

const SPAWN_TO_PLAYING_TIMEOUT_MS = 15_000  // 15s
// Brief settle window after killing the prior mpv before spawning a new one,
// so ALSA hw devices fully release. Without this, back-to-back play requests
// (e.g. live HLS → on-demand podcast) can race and crash the new mpv at
// audio init with exit code 2.
const RESPAWN_SETTLE_MS = 300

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

let spawnStartTime: number | null = null
let spawnTimeoutTimer: ReturnType<typeof setTimeout> | null = null
export let currentContentRef: ContentRef | null = null
let nullAudioPlaybackActive = false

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
 * Module plumbing for the mpv-IPC extraction: the spawn-to-playing timer is
 * armed in startPlaybackBody and disarmed by the idle-active property handler,
 * which now lives in ./mpvEvents.ts.
 */
export function clearSpawnTimeout(): void {
  spawnStartTime = null
  if (spawnTimeoutTimer) {
    clearTimeout(spawnTimeoutTimer)
    spawnTimeoutTimer = null
  }
}

// ── Process Management ───────────────────────────────────────────────────────

/**
 * Teardown body for the spawn-to-playing timeout.
 *
 * Factored out of the `setTimeout` callback so tests can invoke it directly
 * without needing to arm a real timer. Routes the kill through `playbackSerial`
 * so no queued caller-initiated mutator (duckPlayback, stopPlayback, etc.) can
 * be mid-sendIpcCommand when the spawn-timeout kills mpvProcess.
 *
 * The `state !== 'loading'` re-check lives inside the queue body so it observes
 * the post-wait state, not a stale snapshot from when the timer fired.
 * Exported as `__runSpawnTimeoutTeardownForTests`.
 */
function runSpawnTimeoutTeardown(): Promise<void> {
  return playbackSerial(async () => {
    if (currentState.state !== 'loading') return
    // Use killMpvInternal (no-queue) because we're already inside the queue.
    await killMpvInternal('SIGTERM')
    transitionTo('error', {
      reason: 'playback_failed_to_start',
      message: 'mpv did not start playback within 15s',
    })
  })
}

/**
 * Test seam: set currentContentRef so performWatchdogRespawn does not
 * short-circuit on `if (!currentContentRef) return`.
 */
export function __setContentRefForTests(ref: ContentRef | null): void {
  currentContentRef = ref
}

/**
 * Test seam: direct access to runSpawnTimeoutTeardown for concurrency tests.
 * Not part of the public API surface.
 */
export const __runSpawnTimeoutTeardownForTests = (): Promise<void> => runSpawnTimeoutTeardown()

// ── Public API ───────────────────────────────────────────────────────────────

export async function startPlayback(
  contentRef: ContentRef,
  audioOut?: string,
): Promise<PlaybackState> {
  return playbackSerial(() => startPlaybackBody(contentRef, audioOut))
}

/**
 * Re-spawn the currently-playing content on the active zone's PipeWire sink.
 * Injected into the zone module as its {@link RerouteContentFn}: a zone switch
 * (or the mid-stream living-room fallback) calls this so content follows the new
 * zone. The new sink is read inside `startPlaybackBody` via `activePlaybackSink`,
 * so the caller only has to set the effective zone first.
 *
 * Lock-free: every caller already holds the playback mutex (setZone /
 * fallbackToKitchen run inside `playbackSerial`), so this must NOT re-enter it.
 * No-op when nothing is playing or audio is not on PipeWire. The move is a
 * kill+respawn (short audible gap) because the `pw-metadata` retarget verb does
 * not relocate a running mpv on this WirePlumber stack (verified 2026-06-09).
 * On-demand content resumes near its position via `--start`; live HLS rejoins
 * the live edge.
 */
export async function reroutePlaybackBody(): Promise<void> {
  if (getAudioOut() !== 'pipewire') return
  if (currentContentRef === null || mpvProcess === null || mpvProcess.exitCode !== null) return
  const ref = currentContentRef
  const opts: { startAtSeconds?: number } = {}
  if (!isLiveRadioHls(ref) && typeof currentState.mediaTime === 'number' && currentState.mediaTime > 0) {
    opts.startAtSeconds = Math.floor(currentState.mediaTime)
  }
  await startPlaybackBody(ref, getAudioOut(), opts)
}

export async function startPlaybackBody(
  contentRef: ContentRef,
  audioOut?: string,
  opts?: { startAtPercent?: number; startAtSeconds?: number },
): Promise<PlaybackState> {
  // Enforce single-instance: kill existing mpv if alive, then briefly let
  // ALSA release the device before the next spawn (see RESPAWN_SETTLE_MS).
  const wasPlaying = mpvProcess !== null && mpvProcess.exitCode === null
  if (wasPlaying) {
    await killMpv('SIGTERM')
  }

  const effectiveAudioOut = audioOut || getAudioOut()
  validateAudioOut(effectiveAudioOut)

  currentContentRef = contentRef

  if (effectiveAudioOut === 'null') {
    // vz/CI guests validate the voice pipeline without an audio device or sink.
    nullAudioPlaybackActive = true
    currentState = {
      state: 'playing',
      title: contentRef.title,
      source: contentRef.source,
      startedAt: new Date().toISOString(),
      duration: null,
      stationId: contentRef.stationId,
    }
    return getState()
  }

  nullAudioPlaybackActive = false

  if (wasPlaying && effectiveAudioOut !== 'null') {
    await delay(RESPAWN_SETTLE_MS)
  }

  const cookieHeader = shouldAttachCookieHeader(contentRef)
    ? await getCookieHeader(contentRef.url)
    : undefined
  // Choose the PipeWire sink for the active zone so mpv launches directly on it
  // (every spawn — initial play, watchdog respawn, seek reopen, zone switch).
  // Null on the alsa/null paths, where buildMpvArgs ignores targetSink.
  const targetSink = effectiveAudioOut === 'pipewire' ? activePlaybackSink() : null
  const args = buildMpvArgs(contentRef, effectiveAudioOut, cookieHeader, getPlaybackDevice(), {
    ...opts,
    ...(targetSink ? { targetSink } : {}),
  })

  // Transition to loading
  currentState = {
    state: 'loading',
    title: contentRef.title,
    source: contentRef.source,
    startedAt: new Date().toISOString(),
    stationId: contentRef.stationId,
  }

  // Spawn mpv
  const child = spawn('mpv', args, {
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  setMpvProcessInternal(child)

  // Drain mpv stdout/stderr and surface each line as a structured log entry.
  // Otherwise the OS pipe buffer fills and back-pressures mpv; worse, we lose
  // the HLS demuxer warnings that explain *why* a stream stalled. Each line
  // gets a `mpv_pid` and `mpv_url_tier` so we can correlate with respawn spans.
  attachMpvOutputCapture(child, contentRef)

  // Handle unexpected mpv exit
  child.on('exit', (code) => {
    if (currentState.state !== 'stopped' && currentState.state !== 'idle') {
      transitionTo('error', {
        reason: 'playback_exited',
        message: `mpv exited unexpectedly with code ${code}`,
        code: code ?? -1,
      })
    } else {
      transitionTo('idle')
    }
  })

  child.on('error', (err) => {
    transitionTo('error', {
      reason: 'playback_failed_to_start',
      message: `Failed to spawn mpv: ${err.message}`,
    })
  })

  // Set spawn-to-playing timeout. The teardown runs inside playbackSerial;
  // surface any rejection as the same playback_failed_to_start error rather
  // than letting `void` swallow it (mirrors performWatchdogRespawn's safety net).
  spawnTimeoutTimer = setTimeout(() => {
    runSpawnTimeoutTeardown().catch((err) => {
      transitionTo('error', {
        reason: 'playback_failed_to_start',
        message: `Spawn-timeout teardown failed: ${err instanceof Error ? err.message : String(err)}`,
      })
    })
  }, SPAWN_TO_PLAYING_TIMEOUT_MS)

  // Connect to IPC socket
  try {
    await connectIpc()

    // Attach message handler
    attachIpcMessageHandlers()

    // Subscribe to property changes
    await subscribeToProperties()
  } catch (err) {
    // IPC connection failed but mpv might still play
    // Log the error but don't fail — mpv might work without IPC
  }

  // Return the current state (should be loading or playing by now)
  return getState()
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
    nullAudioPlaybackActive = false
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
