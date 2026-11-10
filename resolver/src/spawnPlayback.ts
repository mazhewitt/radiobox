// The mpv spawn path: kill-and-respawn of the current content, the
// spawn-to-playing timeout and its teardown, and the zone reroute that rides
// on the same respawn. Extracted verbatim from playback.ts
// (decompose-oversized-source-files); the public `startPlayback` entry point
// stays there and wraps `startPlaybackBody` in the playback serial queue.

import { spawn } from 'node:child_process'
import { setTimeout as delay } from 'node:timers/promises'
import { onPlayStart } from './episodeMemoryHooks.js'
import { handleTerminalDuringEpisode, supersedePendingBackoffRespawn } from './watchdogRespawn.js'
import { getCookieHeader } from './cookieJar.js'
import { playbackSerial } from './serial.js'
import { activePlaybackSink } from './zone.js'
import { duckedVolumePercent } from './volume.js'
import { isPauseIntended, resetBehindLive } from './pauseResume.js'
import {
  connectIpc,
  subscribeToProperties,
  attachIpcMessageHandlers,
} from './mpvIpc.js'
import {
  buildMpvArgs,
  shouldAttachCookieHeader,
  isLiveRadioHls,
} from './mpvArgs.js'
import {
  mpvProcess,
  setMpvProcessInternal,
  killMpv,
  killMpvInternal,
  isKillRequested,
  attachMpvOutputCapture,
} from './mpvProcess.js'
import {
  currentState,
  currentContentRef,
  transitionTo,
  getState,
  getAudioOut,
  getPlaybackDevice,
  validateAudioOut,
  setCurrentStateInternal,
  setCurrentContentRefInternal,
  setNullAudioPlaybackActive,
  type ContentRef,
  type PlaybackState,
} from './playback.js'
import { errorMessage } from './fetchUtil.js'
import { isLiveShimUrl } from './liveShim.js'

const SPAWN_TO_PLAYING_TIMEOUT_MS = 15_000  // 15s
// Brief settle window after killing the prior mpv before spawning a new one,
// so ALSA hw devices fully release. Without this, back-to-back play requests
// (e.g. live HLS → on-demand podcast) can race and crash the new mpv at
// audio init with exit code 2.
export const RESPAWN_SETTLE_MS = 300

let spawnStartTime: number | null = null
let spawnTimeoutTimer: ReturnType<typeof setTimeout> | null = null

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
    // Inside an open stall episode this is one more failed attempt: book the
    // next backoff respawn first (so the kill's exit is absorbed), then kill.
    if (handleTerminalDuringEpisode('failed_to_start')) {
      await killMpvInternal('SIGTERM')
      return
    }
    // Use killMpvInternal (no-queue) because we're already inside the queue.
    await killMpvInternal('SIGTERM')
    transitionTo('error', {
      reason: 'playback_failed_to_start',
      message: 'mpv did not start playback within 15s',
    })
  })
}

/**
 * Test seam: direct access to runSpawnTimeoutTeardown for concurrency tests.
 * Not part of the public API surface.
 */
export const __runSpawnTimeoutTeardownForTests = (): Promise<void> => runSpawnTimeoutTeardown()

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
 *
 * A paused session stays paused (row G of
 * resolver-playback-pause-and-respawn-fixes): the content is respawned paused
 * on the new sink, and the next /unpause resumes that mpv in place. Paused
 * means row A's pause intent and a paused `/state` (row B's rule, so a stale
 * intent does not hold a playing stream), or a paused respawn still `loading`
 * (a switch straight back), whose position is the one it was spawned at.
 */
export async function reroutePlaybackBody(): Promise<void> {
  if (getAudioOut() !== 'pipewire') return
  if (currentContentRef === null || mpvProcess === null || mpvProcess.exitCode !== null) return
  const ref = currentContentRef
  if (isSessionPaused()) {
    const positionS = currentState.mediaTime ?? lastSpawnStartSeconds()
    await startPlaybackBody(ref, getAudioOut(), { ...resumeStartOpts(ref, positionS), paused: true })
    return
  }
  await startPlaybackBody(ref, getAudioOut(), resumeStartOpts(ref, currentState.mediaTime))
}

// The current mpv was spawned paused by a zone reroute (row G) or a live-shim
// swap (row H).
let spawnedPaused = false

/**
 * A resolver-initiated replacement keeps the session paused (rows G, H): row
 * A's pause intent and a paused `/state` (row B's rule, so a stale intent does
 * not hold a playing stream), or a paused respawn still `loading`.
 */
export function isSessionPaused(): boolean {
  if (isPauseIntended() && currentState.state === 'paused') return true
  return currentState.state === 'loading' && spawnedPausedHeld()
}

/**
 * The current mpv was spawned paused (row G) and the pause intent still holds:
 * once it loads, `/state` is `paused`, not `playing` (mpvEvents), and a zone
 * switch while it is still `loading` respawns it paused again.
 */
export function spawnedPausedHeld(): boolean {
  return spawnedPaused && isPauseIntended()
}

/**
 * The spawn options that make a kill+respawn of `ref` pick up where it was:
 * `--start=<floor(positionS)>` for on-demand content, nothing for live radio
 * (which rejoins the live edge) or when there is no usable position. Shared by
 * the zone reroute and the watchdog respawn — the watchdog used to respawn
 * from the top, which turned a resume seek that stalled while buffering (More
 * or Less at 7 min in, 2026-09-13) into the episode restarting from 0 after
 * the box had just announced "from 7 minutes in".
 */
export function resumeStartOpts(
  ref: ContentRef,
  positionS: number | null | undefined,
): { startAtSeconds?: number; startFromEndSeconds?: number } {
  // A rewound shim keeps its lag behind live (see liveShimLagS). Checked before
  // isLiveRadioHls, which a shim ref also satisfies (tier2, `.m3u8`).
  if (isLiveShimUrl(ref)) {
    const lag = liveShimLagS()
    return lag === null ? {} : { startFromEndSeconds: lag }
  }
  if (isLiveRadioHls(ref)) return {}
  if (typeof positionS !== 'number' || !Number.isFinite(positionS) || positionS <= 0) return {}
  return { startAtSeconds: Math.floor(positionS) }
}

/** Options for a spawn: where mpv starts (`startAtPercent`, `startAtSeconds`, or `startFromEndSeconds` back from the end) and whether it starts paused. */
export type SpawnOpts = { startAtPercent?: number; startAtSeconds?: number; startFromEndSeconds?: number; paused?: boolean }

// When the current mpv was spawned positioned from the end (a live shim), for
// liveShimLagS. Null for any other spawn.
let shimSpawnedAtMs: number | null = null
// That shim's `--start=-N` placement, stamped with it (not with lastSpawnOpts,
// which a spawn that fails early would already have overwritten).
let shimPlacementS: number | null = null

/** The `--start=-N` the current mpv was spawned with (a live shim), if any. */
export const lastSpawnStartFromEndSeconds = (): number | null => shimPlacementS

/**
 * How far behind live the listener on the current shim is, in seconds: how far
 * behind its snapshot's end it is (`duration - time-pos`, or its placement
 * while it has not reported them yet) plus the seconds since that shim was
 * spawned, since its snapshot ended at about the spawn. Stays constant while
 * playing at 1×; grows while paused, stalled or loading. A respawn reopens a
 * NEW snapshot ending about now, so `--start=-<lag>` puts the listener back
 * where they were; without it the shim opens at its oldest point, ~6 h back
 * (live-rewind-lands-on-target). Null when the current mpv is not a
 * positioned shim.
 */
export function liveShimLagS(): number | null {
  const placed = shimPlacementS
  if (placed === null || shimSpawnedAtMs === null) return null
  const d = currentState.duration
  const t = currentState.mediaTime
  const behindEnd = typeof d === 'number' && d > 0 && typeof t === 'number' ? Math.max(0, d - t) : placed
  return Math.round(behindEnd + (Date.now() - shimSpawnedAtMs) / 1000)
}

/** Test seam: the `opts` the most recent `startPlaybackBody` call was given. */
let lastSpawnOpts: SpawnOpts | undefined
export const __lastSpawnOptsForTests = () => lastSpawnOpts
/** The `--start` seconds the current mpv was spawned with, if any. */
export const lastSpawnStartSeconds = (): number | null => lastSpawnOpts?.startAtSeconds ?? null

/**
 * mpv process exit. Inside an open stall episode an unexpected exit is one
 * more failed attempt (see handleTerminalDuringEpisode); otherwise it is
 * `playback_exited`, or `idle` after a stop.
 */
export function handleMpvExit(code: number | null): void {
  if (currentState.state !== 'stopped' && currentState.state !== 'idle') {
    if (handleTerminalDuringEpisode('exited')) return
    transitionTo('error', {
      reason: 'playback_exited',
      message: `mpv exited unexpectedly with code ${code}`,
      code: code ?? -1,
    })
  } else {
    transitionTo('idle')
  }
}

/**
 * A replacement failed after the resolver killed the old mpv and before it
 * spawned a new one. The killed mpv's exit was ignored as requested (row D),
 * so settle `/state` here as that exit would have: one more failed attempt
 * inside a stall episode, otherwise `error`. It must not keep reporting the
 * killed stream. No-op once a new mpv is running, or after a stop.
 */
export function settleFailedReplacement(err: unknown): void {
  if (mpvProcess !== null && mpvProcess.exitCode === null) return
  if (currentState.state === 'stopped' || currentState.state === 'idle') return
  if (handleTerminalDuringEpisode('respawn_failed')) return
  transitionTo('error', {
    reason: 'playback_respawn_failed',
    message: `mpv replacement failed: ${errorMessage(err)}`,
  })
}

export async function startPlaybackBody(
  contentRef: ContentRef,
  audioOut?: string,
  opts?: SpawnOpts,
): Promise<PlaybackState> {
  // This call kills a running mpv itself (a /play over playing content, a zone
  // reroute): if it then fails before spawning, it settles /state (row D).
  const replacing = mpvProcess !== null && mpvProcess.exitCode === null
  try {
    return await spawnContent(contentRef, audioOut, opts)
  } catch (err) {
    if (replacing) settleFailedReplacement(err)
    throw err
  }
}

async function spawnContent(
  contentRef: ContentRef,
  audioOut?: string,
  opts?: SpawnOpts,
): Promise<PlaybackState> {
  lastSpawnOpts = opts
  spawnedPaused = opts?.paused === true
  // Disarm the replaced spawn's spawn-to-playing timer. Otherwise a spawn that
  // was still `loading` (e.g. a failed UK attempt before /play's WW fallback)
  // fires its teardown against THIS spawn (bbc-live-stall-recovery/03).
  clearSpawnTimeout()
  // Enforce single-instance: kill existing mpv if alive, then briefly let
  // ALSA release the device before the next spawn (see RESPAWN_SETTLE_MS).
  // The outgoing item's last position, written before it is replaced.
  onPlayStart(currentState)

  const wasPlaying = mpvProcess !== null && mpvProcess.exitCode === null
  if (wasPlaying) {
    await killMpv('SIGTERM')
  }

  const effectiveAudioOut = audioOut || getAudioOut()
  validateAudioOut(effectiveAudioOut)

  // After the kill: this spawn supersedes a booked or /pause-held backoff
  // respawn (rows A, E). Left in place, the booking would replace it, or
  // swallow its exit as a duplicate of the booked attempt.
  supersedePendingBackoffRespawn()
  setCurrentContentRefInternal(contentRef)
  // The new player opens at the live edge (or its own position): the pauses
  // the replaced one sat through no longer hold the listener back.
  resetBehindLive(opts?.paused === true)

  if (effectiveAudioOut === 'null') {
    // vz/CI guests validate the voice pipeline without an audio device or sink.
    setNullAudioPlaybackActive(true)
    shimSpawnedAtMs = null
    shimPlacementS = null
    setCurrentStateInternal({
      state: 'playing',
      title: contentRef.title,
      source: contentRef.source,
      startedAt: new Date().toISOString(),
      duration: null,
      stationId: contentRef.stationId,
      programmeId: contentRef.programmeId,
      episodePid: contentRef.episodePid,
    })
    return getState()
  }

  setNullAudioPlaybackActive(false)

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
  // A duck in effect carries over to the new mpv (row C).
  const volumePercent = duckedVolumePercent()
  const args = buildMpvArgs(contentRef, effectiveAudioOut, cookieHeader, getPlaybackDevice(), {
    ...opts,
    ...(targetSink ? { targetSink } : {}),
    ...(volumePercent !== null ? { volumePercent } : {}),
  })

  // Transition to loading. The shim's spawn time is stamped together with the
  // state replace: a spawn that fails before here keeps the previous mpv's
  // duration/time-pos in /state, and liveShimLagS must keep pairing them
  // with THAT shim's spawn time, not this failed one's.
  shimSpawnedAtMs = opts?.startFromEndSeconds !== undefined ? Date.now() : null
  shimPlacementS = opts?.startFromEndSeconds ?? null
  setCurrentStateInternal({
    state: 'loading',
    title: contentRef.title,
    source: contentRef.source,
    startedAt: new Date().toISOString(),
    stationId: contentRef.stationId,
    programmeId: contentRef.programmeId,
    episodePid: contentRef.episodePid,
  })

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

  // Handle unexpected mpv exit. The resolver's own kill (a stop, or a
  // replacement: zone switch, seek swap, watchdog respawn) is not one; its
  // caller owns the next state (row D).
  child.on('exit', (code) => {
    if (isKillRequested(child)) return
    handleMpvExit(code)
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
        message: `Spawn-timeout teardown failed: ${errorMessage(err)}`,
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
