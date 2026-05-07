import { spawn, ChildProcess } from 'node:child_process'
import { connect, Socket } from 'node:net'
import { existsSync, unlinkSync } from 'node:fs'
import { setTimeout as delay } from 'node:timers/promises'
import { getCookieHeader, isBbcRelatedUrl } from './cookieJar.js'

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
}

export interface ContentRef {
  url: string
  title: string
  source: string
  tier?: string
  cookieRequired?: boolean
}

export interface PlaybackError extends Error {
  reason: string
  code?: number
}

// ── Constants ────────────────────────────────────────────────────────────────

const IPC_SOCKET_PATH = '/tmp/mpv-ipc.sock'
const SPAWN_TO_PLAYING_TIMEOUT_MS = 15_000  // 15s
const STALLED_STREAM_TIMEOUT_MS = 30_000    // 30s
const KILL_GRACE_MS = 2_000                  // 2s grace before SIGKILL
// Brief settle window after killing the prior mpv before spawning a new one,
// so ALSA hw devices fully release. Without this, back-to-back play requests
// (e.g. live HLS → on-demand podcast) can race and crash the new mpv at
// audio init with exit code 2.
const RESPAWN_SETTLE_MS = 300
const IPC_COMMAND_TIMEOUT_MS = 1_000

const VALID_AUDIO_OUT = new Set(['alsa', 'null'])

// ── State ────────────────────────────────────────────────────────────────────

let mpvProcess: ChildProcess | null = null
let ipcSocket: Socket | null = null
let currentState: PlaybackState = { state: 'idle' }
let ipcMessageBuffer = ''
let stalledStreamTimer: ReturnType<typeof setTimeout> | null = null
let lastPlaybackTime: number | null = null
let lastPlaybackTimeUpdate: number | null = null
let spawnStartTime: number | null = null
let spawnTimeoutTimer: ReturnType<typeof setTimeout> | null = null
let ipcConnected = false
let currentContentRef: ContentRef | null = null
let nullAudioPlaybackActive = false
let nextIpcRequestId = 0
const pendingIpcResponses = new Map<number, {
  resolve: () => void
  reject: (error: Error) => void
  timeout: ReturnType<typeof setTimeout>
}>()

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

function getAudioOut(): string {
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

export function buildPauseIpcCommands(audioOut: string): Array<Array<string | boolean>> {
  const commands: Array<Array<string | boolean>> = [['set_property', 'pause', true]]
  if (audioOut === 'alsa') {
    commands.push(['set_property', 'ao', 'null'])
  }
  return commands
}

export function buildUnpauseIpcCommands(audioOut: string): Array<Array<string | boolean>> {
  const commands: Array<Array<string | boolean>> = []
  if (audioOut === 'alsa') {
    commands.push(['set_property', 'ao', 'alsa'])
  }
  commands.push(['set_property', 'pause', false])
  return commands
}

function shouldAttachCookieHeader(contentRef: ContentRef): boolean {
  // Explicit opt-out wins. Some BBC streams (e.g. the unauthenticated
  // nonuk live-radio Cloudfront manifest) don't need cookies and the full
  // BBC cookie jar is large enough to trip ffmpeg's "overlong headers"
  // guard — so the resolver path that picks those URLs sets
  // cookieRequired:false to suppress the default BBC-host attach.
  if (contentRef.cookieRequired === false) return false
  return Boolean(contentRef.cookieRequired) || isBbcRelatedUrl(contentRef.url)
}

export function buildMpvArgs(
  contentRef: ContentRef,
  audioOut: string,
  cookieHeader?: string,
  audioDevice?: string | null,
): string[] {
  const args = [
    '--no-video',
    '--idle=once',
    `--input-ipc-server=${IPC_SOCKET_PATH}`,
    `--ao=${audioOut}`,
  ]

  if (audioOut === 'alsa' && audioDevice && audioDevice.length > 0) {
    args.push(`--audio-device=alsa/${audioDevice}`)
  }

  if (cookieHeader && shouldAttachCookieHeader(contentRef)) {
    args.push(`--http-header-fields=Cookie: ${cookieHeader}`)
  }

  args.push(contentRef.url)
  return args
}

// ── IPC Message Parsing ──────────────────────────────────────────────────────

interface MpvEvent {
  event?: string
  data?: Record<string, unknown>
  id?: number
  request_id?: number
  error?: string
  [key: string]: unknown
}

function parseMpvMessages(data: string): void {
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
    settlePendingIpcResponse(responseId, event.error)
  }
}

function settlePendingIpcResponse(responseId: number, error?: string): void {
  const pending = pendingIpcResponses.get(responseId)
  if (!pending) return

  pendingIpcResponses.delete(responseId)
  clearTimeout(pending.timeout)

  if (error && error !== 'success') {
    pending.reject(new Error(`mpv IPC command failed: ${error}`))
    return
  }

  pending.resolve()
}

function rejectPendingIpcResponses(reason: string): void {
  for (const [responseId, pending] of pendingIpcResponses) {
    pendingIpcResponses.delete(responseId)
    clearTimeout(pending.timeout)
    pending.reject(new Error(reason))
  }
}

let observeCommandId = 0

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
      spawnStartTime = null
      if (spawnTimeoutTimer) {
        clearTimeout(spawnTimeoutTimer)
        spawnTimeoutTimer = null
      }
      transitionTo('playing')
    }
  }
}

function handlePlaybackTimeChange(value: number): void {
  if (typeof value === 'number' && isFinite(value)) {
    const now = Date.now()

    // State: update mediaTime
    currentState.mediaTime = value

    // Stalled-stream detection
    if (currentState.state === 'playing') {
      if (lastPlaybackTime !== null && lastPlaybackTimeUpdate !== null) {
        const timeDelta = value - lastPlaybackTime
        // Only consider it stalled if time hasn't advanced meaningfully
        if (timeDelta < 0.5) {
          // Nearly no progress — check if we've been stuck long enough
          if (now - lastPlaybackTimeUpdate > STALLED_STREAM_TIMEOUT_MS) {
            transitionTo('error', { reason: 'playback_stalled', message: 'Stream stalled — no playback-time progress for 30s' })
            return
          }
        } else {
          // Progress was made, reset the timer
          lastPlaybackTimeUpdate = now
        }
      } else {
        lastPlaybackTime = value
        lastPlaybackTimeUpdate = now
      }
    }
  }
}

function handleDurationChange(value: number): void {
  if (typeof value === 'number' && isFinite(value)) {
    currentState.duration = value
  } else {
    currentState.duration = null
  }
}

function handleEofReached(value: boolean): void {
  if (value === true && (currentState.state === 'playing' || currentState.state === 'paused')) {
    transitionTo('stopped')
  }
}

function handleMediaTitleChange(value: string): void {
  if (typeof value === 'string' && value) {
    currentState.title = value
  }
}

// ── State Machine ────────────────────────────────────────────────────────────

function transitionTo(newState: PlaybackStateValue, errorInfo?: { reason: string; message: string; code?: number }): void {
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

  // Clear stalled stream timer on state change
  if (newState !== 'playing') {
    clearStalledTimer()
  }

  startStalledTimer(newState)
}

function startStalledTimer(state: PlaybackStateValue): void {
  clearStalledTimer()
  if (state !== 'playing') return

  lastPlaybackTime = currentState.mediaTime ?? null
  lastPlaybackTimeUpdate = Date.now()
}

function clearStalledTimer(): void {
  if (stalledStreamTimer) {
    clearTimeout(stalledStreamTimer)
    stalledStreamTimer = null
  }
}

// ── Process Management ───────────────────────────────────────────────────────

async function killMpv(signal: 'SIGTERM' | 'SIGKILL' = 'SIGTERM'): Promise<void> {
  return new Promise((resolve) => {
    if (!mpvProcess) {
      resolve()
      return
    }
    if (mpvProcess.exitCode !== null || mpvProcess.signalCode) {
      mpvProcess = null
      resolve()
      return
    }
    const timeout = setTimeout(() => {
      if (mpvProcess && mpvProcess.pid) {
        try { process.kill(mpvProcess.pid, 'SIGKILL') } catch { /* already dead */ }
      }
      mpvProcess = null
      cleanupIpc()
      resolve()
    }, KILL_GRACE_MS)

    mpvProcess.on('exit', () => {
      clearTimeout(timeout)
      mpvProcess = null
      cleanupIpc()
      resolve()
    })

    try { mpvProcess.kill(signal) } catch { /* already dead */ }
  })
}

function cleanupIpc(): void {
  ipcConnected = false
  if (ipcSocket) {
    ipcSocket.destroy()
    ipcSocket = null
  }
  ipcMessageBuffer = ''

  // Remove the stale socket file synchronously; otherwise the next mpv spawn
  // can race against a still-bound socket and exit at init.
  if (existsSync(IPC_SOCKET_PATH)) {
    try { unlinkSync(IPC_SOCKET_PATH) } catch { /* ignore */ }
  }
}

async function connectIpc(maxRetries = 10, retryDelayMs = 200): Promise<Socket> {
  return new Promise((resolve, reject) => {
    let attempts = 0

    function tryConnect(): void {
      if (attempts >= maxRetries) {
        reject(new Error('Failed to connect to mpv IPC socket within timeout'))
        return
      }
      attempts++

      if (!existsSync(IPC_SOCKET_PATH)) {
        setTimeout(tryConnect, retryDelayMs)
        return
      }

      const socket = connect(IPC_SOCKET_PATH)
      socket.on('connect', () => {
        ipcSocket = socket
        ipcConnected = true
        resolve(socket)
      })
      socket.on('error', () => {
        rejectPendingIpcResponses('mpv IPC socket error')
        setTimeout(tryConnect, retryDelayMs)
      })
    }

    tryConnect()
  })
}

async function sendIpcCommand(command: Record<string, unknown>): Promise<void> {
  if (!ipcSocket || !ipcConnected) return

  const socket = ipcSocket
  nextIpcRequestId += 1
  const requestId = nextIpcRequestId
  const payload = JSON.stringify({ ...command, request_id: requestId }) + '\n'

  await new Promise<void>((resolve, reject) => {
    const timeout = setTimeout(() => {
      pendingIpcResponses.delete(requestId)
      reject(new Error('mpv IPC command timed out'))
    }, IPC_COMMAND_TIMEOUT_MS)

    pendingIpcResponses.set(requestId, { resolve, reject, timeout })

    try {
      socket.write(payload)
    } catch (error) {
      pendingIpcResponses.delete(requestId)
      clearTimeout(timeout)
      reject(error instanceof Error ? error : new Error(String(error)))
    }
  })
}

async function subscribeToProperties(): Promise<void> {
  const properties = ['pause', 'idle-active', 'playback-time', 'duration', 'eof-reached', 'media-title']

  for (const propName of properties) {
    observeCommandId++
    await sendIpcCommand({
      command: ['observe_property', observeCommandId, propName],
    })
  }
}

// ── Public API ───────────────────────────────────────────────────────────────

export async function startPlayback(
  contentRef: ContentRef,
  audioOut?: string,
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
  const args = buildMpvArgs(contentRef, effectiveAudioOut, cookieHeader, getPlaybackDevice())

  // Transition to loading
  currentState = {
    state: 'loading',
    title: contentRef.title,
    source: contentRef.source,
    startedAt: new Date().toISOString(),
  }

  // Spawn mpv
  mpvProcess = spawn('mpv', args, {
    stdio: ['ignore', 'pipe', 'pipe'],
  })

  // Handle unexpected mpv exit
  mpvProcess.on('exit', (code) => {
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

  mpvProcess.on('error', (err) => {
    transitionTo('error', {
      reason: 'playback_failed_to_start',
      message: `Failed to spawn mpv: ${err.message}`,
    })
  })

  // Set spawn-to-playing timeout
  spawnTimeoutTimer = setTimeout(() => {
    if (currentState.state === 'loading') {
      // mpv didn't start playing within timeout
      killMpv('SIGTERM').then(() => {
        transitionTo('error', {
          reason: 'playback_failed_to_start',
          message: 'mpv did not start playback within 15s',
        })
      })
    }
  }, SPAWN_TO_PLAYING_TIMEOUT_MS)

  // Connect to IPC socket
  try {
    await connectIpc()

    // Attach message handler
    if (ipcSocket) {
      ipcSocket.on('data', (data: Buffer) => {
        parseMpvMessages(data.toString())
      })
      ipcSocket.on('close', () => {
        ipcConnected = false
        ipcSocket = null
      })
    }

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

export async function stopPlayback(): Promise<PlaybackState> {
  if (nullAudioPlaybackActive) {
    nullAudioPlaybackActive = false
    transitionTo('idle')
    return getState()
  }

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

// ── Cleanup on process exit ──────────────────────────────────────────────────

process.on('exit', () => {
  if (mpvProcess && mpvProcess.pid) {
    try { process.kill(mpvProcess.pid, 'SIGTERM') } catch { /* ignore */ }
  }
})

process.on('SIGTERM', () => {
  if (mpvProcess && mpvProcess.pid) {
    try { process.kill(mpvProcess.pid, 'SIGTERM') } catch { /* ignore */ }
  }
  process.exit()
})

process.on('SIGINT', () => {
  if (mpvProcess && mpvProcess.pid) {
    try { process.kill(mpvProcess.pid, 'SIGTERM') } catch { /* ignore */ }
  }
  process.exit()
})

// ── Re-exports for legacy slice-6 browser playback (still used by index.ts /status etc.) ──

export {
  PlaybackControlNotFoundError,
  NoMediaOnPageError,
  playbackPlay,
  playbackPause,
  playbackStop,
  getPlaybackState,
} from './browserPlayback.js'
