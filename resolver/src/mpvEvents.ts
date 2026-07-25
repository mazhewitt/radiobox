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
import { clearSpawnTimeout } from './spawnPlayback.js'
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
      // Normal end of stream
      transitionTo('stopped')
    }
  } else if (value === false) {
    // mpv is no longer idle — it's playing content
    if (currentState.state === 'loading') {
      clearSpawnTimeout()
      transitionTo('playing')
    }
  }
}

function handlePlaybackTimeChange(value: number): void {
  if (typeof value === 'number' && isFinite(value)) {
    currentState.mediaTime = value
  }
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

  transitionTo('stopped')
}

function handleMediaTitleChange(value: string): void {
  if (typeof value === 'string' && value) {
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
