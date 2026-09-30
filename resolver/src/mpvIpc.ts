// mpv JSON-IPC transport: the unix-socket connection, the request/response
// ledger, the send/get primitives and their test seams. Extracted verbatim
// from playback.ts (decompose-oversized-source-files); the message parsing and
// event handling it feeds live in ./mpvEvents.ts.

import { connect, Socket } from 'node:net'
import { existsSync, unlinkSync } from 'node:fs'
import { parseMpvMessages, resetMpvMessageBuffer } from './mpvEvents.js'

export const IPC_SOCKET_PATH = '/tmp/mpv-ipc.sock'
export const IPC_COMMAND_TIMEOUT_MS = 1_000

// Player config (like initAudioOut): the mpv IPC socket path. Defaults to
// IPC_SOCKET_PATH; feeds `--input-ipc-server=` (buildMpvArgs) and the IPC
// connect/unlink here. Tests point it at a per-file temp path.
let ipcSocketPath = IPC_SOCKET_PATH

export function initMpvIpcSocketPath(path: string): void {
  ipcSocketPath = path
}

export function getMpvIpcSocketPath(): string {
  return ipcSocketPath
}

let ipcSocket: Socket | null = null
export let ipcConnected = false
let nextIpcRequestId = 0
const pendingIpcResponses = new Map<number, {
  resolve: (data?: unknown) => void
  reject: (error: Error) => void
  timeout: ReturnType<typeof setTimeout>
}>()

export function settlePendingIpcResponse(responseId: number, error?: string, data?: unknown): void {
  const pending = pendingIpcResponses.get(responseId)
  if (!pending) return

  pendingIpcResponses.delete(responseId)
  clearTimeout(pending.timeout)

  if (error && error !== 'success') {
    pending.reject(new Error(`mpv IPC command failed: ${error}`))
    return
  }

  pending.resolve(data)
}

function rejectPendingIpcResponses(reason: string): void {
  for (const [responseId, pending] of pendingIpcResponses) {
    pendingIpcResponses.delete(responseId)
    clearTimeout(pending.timeout)
    pending.reject(new Error(reason))
  }
}

let observeCommandId = 0

export function cleanupIpc(): void {
  ipcConnected = false
  if (ipcSocket) {
    ipcSocket.destroy()
    ipcSocket = null
  }
  resetMpvMessageBuffer()

  // Remove the stale socket file synchronously; otherwise the next mpv spawn
  // can race against a still-bound socket and exit at init.
  if (existsSync(ipcSocketPath)) {
    try { unlinkSync(ipcSocketPath) } catch { /* ignore */ }
  }
}

export const IPC_CONNECT_MAX_RETRIES = 10
export const IPC_CONNECT_RETRY_DELAY_MS = 200

export async function connectIpc(maxRetries = IPC_CONNECT_MAX_RETRIES, retryDelayMs = IPC_CONNECT_RETRY_DELAY_MS): Promise<Socket> {
  return new Promise((resolve, reject) => {
    let attempts = 0

    function tryConnect(): void {
      if (attempts >= maxRetries) {
        reject(new Error('Failed to connect to mpv IPC socket within timeout'))
        return
      }
      attempts++

      if (!existsSync(ipcSocketPath)) {
        setTimeout(tryConnect, retryDelayMs)
        return
      }

      const socket = connect(ipcSocketPath)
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

async function sendIpcCommandReal(command: Record<string, unknown>): Promise<void> {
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

    pendingIpcResponses.set(requestId, { resolve: (_data?: unknown) => resolve(), reject, timeout })

    try {
      socket.write(payload)
    } catch (error) {
      pendingIpcResponses.delete(requestId)
      clearTimeout(timeout)
      reject(error instanceof Error ? error : new Error(String(error)))
    }
  })
}

/**
 * Send an mpv IPC `get_property` command and return the typed data value.
 * Returns `null` when IPC is not connected (mpv not running or null-audio mode),
 * when the property is unavailable ("property unavailable" mpv error), or on
 * timeout. Socket-write failures or other IPC errors are still rejected.
 */
async function getMpvPropertyReal<T>(property: string): Promise<T | null> {
  if (!ipcSocket || !ipcConnected) return null

  const socket = ipcSocket
  nextIpcRequestId += 1
  const requestId = nextIpcRequestId
  const payload = JSON.stringify({ command: ['get_property', property], request_id: requestId }) + '\n'

  return new Promise<T | null>((resolve, reject) => {
    const timeout = setTimeout(() => {
      pendingIpcResponses.delete(requestId)
      resolve(null) // treat timeout as unavailable, not fatal
    }, IPC_COMMAND_TIMEOUT_MS)

    pendingIpcResponses.set(requestId, {
      resolve: (data?: unknown) => resolve(data as T),
      reject: (err: Error) => {
        // "property unavailable" means mpv doesn't know the value — resolve null
        // rather than propagating a rejection that would surface as HTTP 500.
        if (err.message.includes('property unavailable')) {
          resolve(null)
        } else {
          reject(err)
        }
      },
      timeout,
    })

    try {
      socket.write(payload)
    } catch (error) {
      pendingIpcResponses.delete(requestId)
      clearTimeout(timeout)
      reject(error instanceof Error ? error : new Error(String(error)))
    }
  })
}

// ── Test seams: overridable IPC primitives ────────────────────────────────────
// These allow unit tests to stub out IPC without a live mpv socket.
// Production code always uses the Real implementations.

type SendIpcCommandFn = (command: Record<string, unknown>) => Promise<void>
type GetMpvPropertyFn = <T>(property: string) => Promise<T | null>

let _sendIpcCommandOverride: SendIpcCommandFn | null = null
let _getMpvPropertyOverride: GetMpvPropertyFn | null = null

export async function sendIpcCommand(command: Record<string, unknown>): Promise<void> {
  if (_sendIpcCommandOverride) return _sendIpcCommandOverride(command)
  return sendIpcCommandReal(command)
}

export async function getMpvProperty<T>(property: string): Promise<T | null> {
  if (_getMpvPropertyOverride) return _getMpvPropertyOverride<T>(property)
  return getMpvPropertyReal<T>(property)
}

/** Test seam: inject a stub for sendIpcCommand. Pass null to restore the real implementation. */
export function __setSendIpcCommandForTests(fn: SendIpcCommandFn | null): void {
  _sendIpcCommandOverride = fn
}

/** Test seam: inject a stub for getMpvProperty. Pass null to restore the real implementation. */
export function __setGetMpvPropertyForTests(fn: GetMpvPropertyFn | null): void {
  _getMpvPropertyOverride = fn
}

export async function subscribeToProperties(): Promise<void> {
  const properties = ['pause', 'idle-active', 'playback-time', 'duration', 'eof-reached', 'media-title']

  for (const propName of properties) {
    observeCommandId++
    await sendIpcCommand({
      command: ['observe_property', observeCommandId, propName],
    })
  }
}

/**
 * Module plumbing for the mpv-IPC extraction: wire the connected socket's
 * data/close handlers. Called by startPlaybackBody right after connectIpc().
 */
export function attachIpcMessageHandlers(): void {
  if (ipcSocket) {
    ipcSocket.on('data', (data: Buffer) => {
      parseMpvMessages(data.toString())
    })
    ipcSocket.on('close', () => {
      ipcConnected = false
      ipcSocket = null
    })
  }
}
