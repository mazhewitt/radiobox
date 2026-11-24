// mpv child-process lifecycle: the process handle itself, the graceful
// kill helpers, the stdout/stderr log capture, and the host-process exit
// hooks that reap a stray mpv. Extracted verbatim from playback.ts
// (decompose-oversized-source-files); the spawn site and the playback state
// machine stay in ./playback.ts.

import { ChildProcess } from 'node:child_process'
import { cleanupIpc } from './mpvIpc.js'
import type { ContentRef } from './playback.js'

export const KILL_GRACE_MS = 2_000                  // 2s grace before SIGKILL

export let mpvProcess: ChildProcess | null = null

// Children the resolver itself killed (to stop or replace them): their `exit`
// is requested, not a playback failure (row D of resolver-playback-pause-and-
// respawn-fixes), so the spawn's exit handler ignores it.
const requestedKills = new WeakSet<ChildProcess>()

/** Did the resolver kill `child` itself (killMpv / killMpvInternal)? */
export function isKillRequested(child: ChildProcess): boolean {
  return requestedKills.has(child)
}

/**
 * Module plumbing for the mpv-process extraction: `mpvProcess` is an ESM live
 * binding, so importers can read it but not reassign it. `startPlaybackBody`
 * publishes the freshly-spawned child through this setter.
 */
export function setMpvProcessInternal(next: ChildProcess | null): void {
  mpvProcess = next
}

/**
 * Internal kill helper — the no-queue body of the current kill logic.
 *
 * MUST be called from inside `playbackSerial` (see No-reentrancy rule at the
 * top of playback.ts). Used by `performWatchdogRespawn` (§2.2) and
 * `runSpawnTimeoutTeardown` (§2.4) which are already inside a queued body.
 * External callers and callers outside a queued body MUST use `killMpv`
 * (the public-ish entry point below) instead.
 *
 * Both this function and `killMpv` consult `_killMpvOverride` so the
 * `__setKillMpvForTests` seam works in both code paths.
 */
export async function killMpvInternal(signal: 'SIGTERM' | 'SIGKILL' = 'SIGTERM'): Promise<void> {
  if (_killMpvOverride) return _killMpvOverride(signal)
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

    requestedKills.add(mpvProcess)
    try { mpvProcess.kill(signal) } catch { /* already dead */ }
  })
}

/**
 * Public-ish kill entry point. Callers already inside a `playbackSerial` body
 * (e.g. `stopPlaybackBody`, `startPlaybackBody`) may call this directly because
 * they are already serialised. Internal-only callers that are themselves inside
 * a queue body (watchdog respawn body, spawn-timeout body) MUST prefer
 * `killMpvInternal` to avoid any confusion about re-entrancy.
 *
 * Consults `_killMpvOverride` (same as `killMpvInternal`) so the test seam
 * works in both code paths.
 */
export async function killMpv(signal: 'SIGTERM' | 'SIGKILL' = 'SIGTERM'): Promise<void> {
  return killMpvInternal(signal)
}

/**
 * Pipe mpv's stdout+stderr into the resolver's log stream as structured JSON
 * lines, one entry per output line. Without this the OS pipe buffer fills and
 * back-pressures mpv, and we have no visibility into HLS demuxer warnings
 * like `parse_playlist error`, segment 4xx/5xx, or reconnect failures.
 *
 * The output is fairly chatty even at default verbosity, so callers should
 * grep the journal by `msg: "mpv stderr"` (or `mpv stdout`) when diagnosing.
 */
/** Stream URLs must never reach resolver logs; keep the rest of the line. */
const STREAM_URL_RE = /https?:\/\/[^\s'"<>]+/gi
function redactStreamUrls(line: string): string {
  return line.replace(STREAM_URL_RE, '[stream-url]')
}

export function attachMpvOutputCapture(child: ChildProcess, ref: ContentRef): void {
  const pid = child.pid ?? 0
  const tier = ref.tier ?? ref.source

  const emit = (stream: 'stdout' | 'stderr', line: string) => {
    if (!line) return
    process.stderr.write(JSON.stringify({
      level: stream === 'stderr' ? 40 : 30,
      time: Date.now(),
      pid: process.pid,
      msg: `mpv ${stream}`,
      mpv_pid: pid,
      mpv_url_tier: tier,
      mpv_line: redactStreamUrls(line),
    }) + '\n')
  }

  for (const stream of ['stdout', 'stderr'] as const) {
    const src = stream === 'stdout' ? child.stdout : child.stderr
    if (!src) continue
    let buf = ''
    src.setEncoding('utf8')
    src.on('data', (chunk: string) => {
      buf += chunk
      const lines = buf.split(/\r?\n/)
      buf = lines.pop() ?? ''
      for (const line of lines) emit(stream, line.trimEnd())
    })
    src.on('end', () => {
      if (buf.length > 0) {
        emit(stream, buf.trimEnd())
        buf = ''
      }
    })
  }
}

// ── Test seam: overridable kill helper ────────────────────────────────────────

type KillMpvFn = (signal: 'SIGTERM' | 'SIGKILL') => Promise<void>
let _killMpvOverride: KillMpvFn | null = null

/**
 * Test seam: inject a stub for the internal kill helper. Pass null to restore
 * the real implementation. Both `killMpv` (public entry point) and
 * `killMpvInternal` (no-queue body) consult this override so the seam works
 * in both code paths.
 */
export function __setKillMpvForTests(fn: KillMpvFn | null): void {
  _killMpvOverride = fn
}

/**
 * Test seam: install a fake mpv process so duck/restore reach past the
 * `mpv_not_running` guard (no real audio device needed). Pass null to clear.
 */
export function __setMpvProcessForTests(fake: { exitCode: number | null } | null): void {
  mpvProcess = fake as unknown as ChildProcess | null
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
