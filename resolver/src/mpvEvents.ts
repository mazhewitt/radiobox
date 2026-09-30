// mpv IPC message parsing and event dispatch: the newline-delimited JSON
// reader, the event router, and the observed-property handlers. Extracted
// verbatim from playback.ts (decompose-oversized-source-files); the socket
// transport that feeds it lives in ./mpvIpc.ts.

import { settlePendingIpcResponse } from './mpvIpc.js'
import {
  currentState,
  currentContentRef,
  transitionTo,
} from './playback.js'
import { clearSpawnTimeout, spawnedPausedHeld } from './spawnPlayback.js'
import { handleTerminalDuringEpisode } from './watchdogRespawn.js'
import { onPlaybackTime, onEof, onPause } from './episodeMemoryHooks.js'
import { REOPEN_THRESHOLD_S, isLiveShimUrl } from './liveShim.js'
import {
  liveShimReopenInFlight,
  maybeTriggerLiveShimReopen,
  performLiveShimReopen,
} from './liveShimReopen.js'

let ipcMessageBuffer = ''

/** Module plumbing: cleanupIpc drops any partial line when the socket dies. */
export function resetMpvMessageBuffer(): void {
  ipcMessageBuffer = ''
}

interface MpvEvent {
  event?: string
  data?: Record<string, unknown>
  id?: number
  request_id?: number
  error?: string
  [key: string]: unknown
}

export function parseMpvMessages(data: string): void {
  ipcMessageBuffer += data

  // mpv sends one JSON object per line
  const lines = ipcMessageBuffer.split('\n')
  // Keep the last partial line in the buffer
  ipcMessageBuffer = lines.pop() || ''

  for (const line of lines) {
    const trimmed = line.trim()
    if (!trimmed) continue
    try {
      const event: MpvEvent = JSON.parse(trimmed)
      handleMpvEvent(event)
    } catch {
      // Skip malformed messages
    }
  }
}

function handleMpvEvent(event: MpvEvent): void {
  // Handle property change events
  if (event.event === 'property-change' || event.event === 'event') {
    handlePropertyChange(event)
  }

  // idle-active=true means mpv has finished with current file
  if (event.event === 'idle-active' && (event.data as any) === true) {
    // Check if this is because playback ended normally
    if (currentState.state === 'playing') {
      // Inside an open stall episode this is a failed attempt, not an end.
      if (handleTerminalDuringEpisode('ended')) return
      transitionTo('stopped')
    }
  }

  // Handle command responses.
  const responseId = event.request_id ?? (event.event === undefined ? event.id : undefined)
  if (responseId !== undefined && event.event === undefined) {
    settlePendingIpcResponse(responseId, event.error, event.data)
  }
}

function handlePropertyChange(event: MpvEvent): void {
  const propName = (event.data as any)?.name ?? event.name
  const value = (event.data as any)?.data ?? event.data

  if (propName === undefined && event.event === 'property-change') {
    // Alternative format: { event: 'property-change', name: '...', data: ... }
    return
  }

  switch (propName) {
    case 'pause':
      handlePauseChange(value)
      break
    case 'idle-active':
      handleIdleChange(value)
      break
    case 'playback-time':
      handlePlaybackTimeChange(value)
      break
    case 'duration':
      handleDurationChange(value)
      break
    case 'eof-reached':
      handleEofReached(value)
      break
    case 'media-title':
      handleMediaTitleChange(value)
      break
  }
}

function handlePauseChange(value: boolean): void {
  if (value === true && currentState.state === 'playing') {
    onPause(currentState)
    transitionTo('paused')
  } else if (value === false && currentState.state === 'paused') {
    transitionTo('playing')
  }
}

function handleIdleChange(value: boolean): void {
  if (value === true) {
    // mpv reports idle-active. If we were loading, this might mean it started playing
    // (mpv goes idle briefly between loading and playing actual content).
    // The key signal: if we were expecting playback and idle stays true for a while,
    // playback didn't start. If idle flips to false quickly, it did.
    if (currentState.state === 'loading') {
      // Still loading — wait for idle-active=false or further signals
      return
    }
    if (currentState.state === 'playing' || currentState.state === 'paused') {
      // Normal end of stream — unless an open stall episode makes it a failed attempt.
      if (handleTerminalDuringEpisode('ended')) return
      transitionTo('stopped')
    }
  } else if (value === false) {
    // mpv is no longer idle — it's playing content, or holding it paused when
    // a zone reroute respawned a paused session paused (row G).
    if (currentState.state === 'loading') {
      clearSpawnTimeout()
      transitionTo(spawnedPausedHeld() ? 'paused' : 'playing')
    }
  }
}

function handlePlaybackTimeChange(value: number): void {
  if (typeof value === 'number' && isFinite(value)) {
    currentState.mediaTime = value
  }
  onPlaybackTime(currentState)
  maybeTriggerLiveShimReopen()
}

function handleDurationChange(value: number): void {
  if (typeof value === 'number' && isFinite(value)) {
    currentState.duration = value
  } else {
    currentState.duration = null
  }
  maybeTriggerLiveShimReopen()
}

function handleEofReached(value: boolean): void {
  if (value !== true) return
  if (currentState.state !== 'playing' && currentState.state !== 'paused') return

  // On a shim-URL snapshot, EOF means we hit the stale snapshot edge — the
  // auto-swap trigger should have fired but didn't (e.g. a network race).
  // Retry the swap to BBC's master live URL once before falling back to
  // the standard stop path.
  if (
    currentContentRef &&
    isLiveShimUrl(currentContentRef) &&
    typeof currentState.duration === 'number' &&
    typeof currentState.mediaTime === 'number' &&
    (currentState.duration - currentState.mediaTime) < REOPEN_THRESHOLD_S
  ) {
    if (!liveShimReopenInFlight) {
      void performLiveShimReopen('watchdog_eof_retry')
    }
    return
  }

  // Inside an open stall episode an EOF is a failed attempt, not an end.
  if (handleTerminalDuringEpisode('ended')) return
  onEof(currentState)
  transitionTo('stopped')
}

/**
 * mpv reports `media-title` from the container's metadata when there is any,
 * and falls back to the URL's own basename when there is not. The fallback is
 * useless as a spoken answer and actively harmful: an HLS master playlist URL
 * carries a query string, so "what's playing" tries to read
 * `pc_hd_abr_v2_uk_hls_master.m3u8?__gda__=1785698703_…` aloud, which on the
 * box overran the 10 s TTS timeout and produced silence (2026-08-02, found
 * after "the news" was retargeted onto a tier3 HLS path).
 *
 * Detect the fallback by asking whether the reported title appears inside the
 * URL we asked mpv to play — mpv derives it from that string, so it always
 * does. A genuine metadata title only matches by coincidence, and when it does
 * we keep the resolver's own title, which is at least as good.
 *
 * Real metadata is still accepted: live radio publishes now-playing track
 * information this way, and updating the title from it is why the property is
 * observed at all.
 */
function isUrlDerivedTitle(value: string): boolean {
  const url = currentContentRef?.url
  return typeof url === 'string' && url.includes(value)
}

function handleMediaTitleChange(value: string): void {
  if (typeof value === 'string' && value && !isUrlDerivedTitle(value)) {
    currentState.title = value
  }
}

export function __triggerHandlePlaybackTimeChangeForTests(value: number): void {
  handlePlaybackTimeChange(value)
}
export function __triggerHandleDurationChangeForTests(value: number): void {
  handleDurationChange(value)
}
export function __triggerHandleEofReachedForTests(value: boolean): void {
  handleEofReached(value)
}
