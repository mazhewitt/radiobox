import { spawn, ChildProcess } from 'node:child_process'
import { connect, Socket } from 'node:net'
import { existsSync, unlinkSync } from 'node:fs'
import { setTimeout as delay } from 'node:timers/promises'
import { performance } from 'node:perf_hooks'
import { getCookieHeader, isBbcRelatedUrl } from './cookieJar.js'
import { withSpan } from './span.js'
import { playbackSerial } from './serial.js'
import { getEffectiveZone, endLivingRoomSessionForStop, activePlaybackSink } from './zone.js'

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

const IPC_SOCKET_PATH = '/tmp/mpv-ipc.sock'
const SPAWN_TO_PLAYING_TIMEOUT_MS = 15_000  // 15s
const KILL_GRACE_MS = 2_000                  // 2s grace before SIGKILL
// Brief settle window after killing the prior mpv before spawning a new one,
// so ALSA hw devices fully release. Without this, back-to-back play requests
// (e.g. live HLS → on-demand podcast) can race and crash the new mpv at
// audio init with exit code 2.
const RESPAWN_SETTLE_MS = 300
// Watchdog respawns on the Pi's C50 ALSA path needed a longer settle than the
// 300 ms used for orchestrator-driven `/play` transitions: the kill races
// against in-flight HLS segment buffers and the dmix slave can still hold the
// hw device when the new mpv tries to open it. 1.5 s consistently dodges the
// exit-code-2 audio-init race on the Pi without making the audible-gap
// noticeably worse than the kill+spawn time itself.
const WATCHDOG_RESPAWN_SETTLE_MS = 1_500
const IPC_COMMAND_TIMEOUT_MS = 1_000

// ── Watchdog constants ───────────────────────────────────────────────────────

const DEFAULT_PLAYBACK_STALL_MS = 6_000
const WATCHDOG_TICK_MS = 500
// Per design: at most one respawn per 30s on a given URL. A second stall
// inside that window transitions to `error` instead of looping.
export const WATCHDOG_RATE_LIMIT_MS = 30_000
// "Advance" is defined as ≥ 0.5s of playback-time progress. Below this we
// treat the stream as frozen.
export const WATCHDOG_MIN_DELTA_S = 0.5

// `pipewire` added by pipewire-airplay-zones (task 3.1): mpv plays to the
// PipeWire graph (--ao=pipewire, no ALSA --audio-device), and the pause/unpause
// device-release IPC fires for it like alsa.
const VALID_AUDIO_OUT = new Set(['alsa', 'pipewire', 'null'])

// ── State ────────────────────────────────────────────────────────────────────

let mpvProcess: ChildProcess | null = null
let ipcSocket: Socket | null = null
let currentState: PlaybackState = { state: 'idle' }
let ipcMessageBuffer = ''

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

// voice-timers §4.4 — track current mpv volume so duck/restore can do
// percent math without needing a get_property round-trip. Default 100
// matches mpv's startup default; both stay in sync because the resolver
// is the only thing setting this property.
let currentVolumePercent = 100
let preDuckVolumePercent: number | null = null
let spawnStartTime: number | null = null
let spawnTimeoutTimer: ReturnType<typeof setTimeout> | null = null
let ipcConnected = false
let currentContentRef: ContentRef | null = null
let nullAudioPlaybackActive = false
let nextIpcRequestId = 0
const pendingIpcResponses = new Map<number, {
  resolve: (data?: unknown) => void
  reject: (error: Error) => void
  timeout: ReturnType<typeof setTimeout>
}>()

// ── Watchdog state ───────────────────────────────────────────────────────────

interface WatchdogTracker {
  // Last playback-time value we observed advancing (and the wall-clock when we
  // observed it). When playback-time stops moving, `lastAdvanceWallMs` is the
  // anchor we measure stall_ms against.
  lastAdvancingPlaybackTime: number | null
  lastAdvanceWallMs: number | null
  // Recent watchdog-driven respawns keyed by ContentRef.url, ordered oldest
  // first. We prune entries older than WATCHDOG_RATE_LIMIT_MS on each check.
  recentRespawnsByUrl: Map<string, number[]>
}

const watchdogTracker: WatchdogTracker = {
  lastAdvancingPlaybackTime: null,
  lastAdvanceWallMs: null,
  recentRespawnsByUrl: new Map(),
}

let watchdogTimer: ReturnType<typeof setInterval> | null = null
let watchdogStallMs: number = DEFAULT_PLAYBACK_STALL_MS
let watchdogRespawnInFlight: boolean = false

// ── Live-shim reopen constants and state ──────────────────────────────────────

/**
 * How many seconds before the shim snapshot's EOF the proactive reopen fires.
 * Default 45s; override via RADIOBOX_LIVE_SHIM_REOPEN_S.
 */
const REOPEN_THRESHOLD_S: number = (() => {
  const raw = process.env.RADIOBOX_LIVE_SHIM_REOPEN_S
  const n = raw ? parseInt(raw, 10) : 45
  return Number.isFinite(n) && n > 0 ? n : 45
})()

let liveShimReopenInFlight: boolean = false

// ── Watchdog: pure evaluator (testable with a fake clock) ────────────────────

export type WatchdogDecision =
  | { kind: 'ok' }
  | { kind: 'no-advance-yet' }
  | { kind: 'paused' }
  | { kind: 'ipc-disconnected' }
  | { kind: 'disabled' }
  | { kind: 'respawn'; stallMs: number; lastPlaybackTime: number; consecutive: number }
  | { kind: 'error'; reason: 'playback_stalled_repeatedly'; stallMs: number; lastPlaybackTime: number; consecutive: number }

export interface WatchdogObservation {
  // Cached playback-time and wall-clock at the moment of the tick.
  playbackTime: number | null
  nowMs: number
  // Resolver-level state at the tick. The watchdog only fires while playing.
  state: PlaybackStateValue
  ipcConnected: boolean
  // ContentRef url is the rate-limit key.
  contentRefUrl: string | null
  // RADIOBOX_PLAYBACK_STALL_MS; 0 disables the watchdog.
  stallThresholdMs: number
}

/**
 * One watchdog tick. Pure: no I/O, no timers — the caller is responsible for
 * actually killing/respawning mpv when this returns 'respawn' or 'error'.
 *
 * Bookkeeping (lastAdvancingPlaybackTime, lastAdvanceWallMs, recentRespawnsByUrl)
 * is mutated on `tracker` so that the same in-memory tracker reflects the
 * decision across ticks. On 'respawn', the timestamp of this tick is appended
 * to recentRespawnsByUrl[contentRefUrl] *before* returning, and the advance
 * anchors are reset so the next tick after the respawn waits a fresh stall
 * window before firing again.
 */
export function evaluateWatchdogTick(
  obs: WatchdogObservation,
  tracker: WatchdogTracker,
): WatchdogDecision {
  if (obs.stallThresholdMs <= 0) return { kind: 'disabled' }
  if (!obs.ipcConnected) return { kind: 'ipc-disconnected' }
  if (obs.state !== 'playing') return { kind: 'paused' }
  if (obs.playbackTime === null) return { kind: 'no-advance-yet' }

  const pt = obs.playbackTime
  const lastPt = tracker.lastAdvancingPlaybackTime
  const lastAdvWall = tracker.lastAdvanceWallMs

  // First tick after entering 'playing' — establish the anchor.
  if (lastPt === null || lastAdvWall === null) {
    tracker.lastAdvancingPlaybackTime = pt
    tracker.lastAdvanceWallMs = obs.nowMs
    return { kind: 'no-advance-yet' }
  }

  if (pt - lastPt >= WATCHDOG_MIN_DELTA_S) {
    tracker.lastAdvancingPlaybackTime = pt
    tracker.lastAdvanceWallMs = obs.nowMs
    return { kind: 'ok' }
  }

  const stallMs = obs.nowMs - lastAdvWall
  if (stallMs < obs.stallThresholdMs) return { kind: 'no-advance-yet' }

  // Stall confirmed. Check the rate limiter.
  const url = obs.contentRefUrl ?? ''
  const recent = tracker.recentRespawnsByUrl.get(url) ?? []
  // Prune older than the rate-limit window.
  const cutoff = obs.nowMs - WATCHDOG_RATE_LIMIT_MS
  const fresh = recent.filter((t) => t >= cutoff)
  // The "consecutive" count includes this stall.
  const consecutive = fresh.length + 1

  if (fresh.length >= 1) {
    // Already respawned within the window: surface as error instead of looping.
    tracker.recentRespawnsByUrl.set(url, fresh)
    return {
      kind: 'error',
      reason: 'playback_stalled_repeatedly',
      stallMs,
      lastPlaybackTime: lastPt,
      consecutive,
    }
  }

  // Permitted respawn: record it and reset advance anchors so the next tick
  // post-respawn waits a fresh stall window.
  fresh.push(obs.nowMs)
  tracker.recentRespawnsByUrl.set(url, fresh)
  tracker.lastAdvancingPlaybackTime = null
  tracker.lastAdvanceWallMs = null

  return {
    kind: 'respawn',
    stallMs,
    lastPlaybackTime: lastPt,
    consecutive,
  }
}

/** Reset bookkeeping when entering or leaving the `playing` state. */
function resetWatchdogAnchors(): void {
  watchdogTracker.lastAdvancingPlaybackTime = null
  watchdogTracker.lastAdvanceWallMs = null
}

/**
 * Test-only: clear the watchdog tracker between cases. The respawn ledger is
 * keyed by URL and persists across sessions in real use, but tests want a
 * clean slate. Not part of the public API surface.
 */
export function __resetWatchdogStateForTests(): void {
  resetWatchdogAnchors()
  watchdogTracker.recentRespawnsByUrl.clear()
  watchdogRespawnInFlight = false
}

/** Read the env-configurable threshold. Centralised so tests can override. */
function readStallThresholdMs(): number {
  const raw = process.env.RADIOBOX_PLAYBACK_STALL_MS
  if (raw === undefined) return DEFAULT_PLAYBACK_STALL_MS
  const parsed = Number(raw)
  if (!Number.isFinite(parsed) || parsed < 0) return DEFAULT_PLAYBACK_STALL_MS
  return Math.floor(parsed)
}

/**
 * Determine the live-radio station name for span labelling, if knowable.
 * The orchestrator already passes the station via ContentRef.title for live
 * radio, but we only emit it when the URL is the live-radio HLS path.
 */
function watchdogStationLabel(): string | undefined {
  if (currentContentRef && isLiveRadioHls(currentContentRef)) {
    return currentContentRef.title
  }
  return undefined
}

async function emitRespawnSpan(attrs: Record<string, unknown>, fn: () => Promise<void>): Promise<void> {
  await withSpan('resolver.mpv.respawn', attrs, fn)
}

async function performWatchdogRespawn(decision: Extract<WatchdogDecision, { kind: 'respawn' }>): Promise<void> {
  if (!currentContentRef) return
  if (watchdogRespawnInFlight) return
  // §2.3: set the in-flight guard synchronously BEFORE entering the queue so
  // a second watchdog tick observes it true even before the queue admits the body.
  watchdogRespawnInFlight = true
  const ref = currentContentRef
  const attrs: Record<string, unknown> = {
    reason: 'stall',
    stall_ms: decision.stallMs,
    last_playback_time: decision.lastPlaybackTime,
    consecutive: decision.consecutive,
    url_tier: ref.tier ?? ref.source,
  }
  const station = watchdogStationLabel()
  if (station) attrs.station = station

  // §2.2: route the entire kill→settle→respawn sequence through playbackSerial
  // as one atomic body so no queued mutator (duckPlayback, pausePlayback, etc.)
  // can be mid-sendIpcCommand when we kill mpvProcess.
  try {
    await playbackSerial(async () => {
      await emitRespawnSpan(attrs, async () => {
        stopWatchdogTimer()
        // Use killMpvInternal (no-queue) because we're already inside the queue.
        await killMpvInternal('SIGTERM')
        await delay(WATCHDOG_RESPAWN_SETTLE_MS)
        // Call startPlaybackBody directly (no-queue) — re-entering via startPlayback
        // would deadlock.
        await startPlaybackBody(ref, getAudioOut())
      })
    })
  } catch (err) {
    // If respawn itself failed, surface as error state and let the existing
    // mpv-exit handler / state machine drive recovery.
    transitionTo('error', {
      reason: 'playback_respawn_failed',
      message: `Watchdog respawn failed: ${err instanceof Error ? err.message : String(err)}`,
    })
  } finally {
    // §2.3: reset the guard after the queue body resolves.
    watchdogRespawnInFlight = false
  }
}

function emitRespawnErrorSpan(decision: Extract<WatchdogDecision, { kind: 'error' }>): void {
  if (!currentContentRef) return
  const ref = currentContentRef
  const attrs: Record<string, unknown> = {
    reason: decision.reason,
    stall_ms: decision.stallMs,
    last_playback_time: decision.lastPlaybackTime,
    consecutive: decision.consecutive,
    url_tier: ref.tier ?? ref.source,
  }
  const station = watchdogStationLabel()
  if (station) attrs.station = station
  // Fire-and-forget: span emission is synchronous (logs once on completion of
  // the awaited fn). We don't need the span result — just the side-effect.
  void withSpan('resolver.mpv.respawn', attrs, async () => {})
}

function watchdogTick(): void {
  // Don't double-fire while a respawn is mid-flight.
  if (watchdogRespawnInFlight) return
  const obs: WatchdogObservation = {
    playbackTime: typeof currentState.mediaTime === 'number' ? currentState.mediaTime : null,
    nowMs: Date.now(),
    state: currentState.state,
    ipcConnected,
    contentRefUrl: currentContentRef?.url ?? null,
    stallThresholdMs: watchdogStallMs,
  }
  const decision = evaluateWatchdogTick(obs, watchdogTracker)
  if (decision.kind === 'respawn') {
    void performWatchdogRespawn(decision)
    return
  }
  if (decision.kind === 'error') {
    emitRespawnErrorSpan(decision)
    transitionTo('error', {
      reason: 'playback_stalled_repeatedly',
      message: `Watchdog: playback_stalled_repeatedly (stall_ms=${decision.stallMs}, consecutive=${decision.consecutive})`,
    })
  }
}

function startWatchdogTimer(): void {
  stopWatchdogTimer()
  watchdogStallMs = readStallThresholdMs()
  if (watchdogStallMs <= 0) return
  resetWatchdogAnchors()
  watchdogTimer = setInterval(watchdogTick, WATCHDOG_TICK_MS)
  // Don't keep the event loop alive on this timer alone (Fastify is the anchor).
  if (typeof watchdogTimer === 'object' && watchdogTimer && typeof (watchdogTimer as any).unref === 'function') {
    ;(watchdogTimer as any).unref()
  }
}

function stopWatchdogTimer(): void {
  if (watchdogTimer) {
    clearInterval(watchdogTimer)
    watchdogTimer = null
  }
}

// ── Shim → master URL auto-swap (D9: two-mode shim) ───────────────────────────
//
// When mpv plays the shim URL after a rewind and the user listens forward to
// the snapshot's edge, they've caught up to wall-clock live. We swap mpv from
// the shim URL to BBC's master live URL so the session continues uninterrupted
// at live without hitting EOF. The same machinery handles the explicit
// `live_edge` mode in /seek and the watchdog EOF retry path.

type LiveShimReopenReason = 'auto_swap' | 'live_edge' | 'watchdog_eof_retry'

// True when the contentRef is the local shim URL (rewound playback). The shim
// URL is `http://127.0.0.1:<port>/live-shim/<station>.m3u8`; the master live
// URL is BBC's Akamai URL. Both the loopback-origin anchor and the path
// fragment must match — a URL with `/live-shim/` in its path but a non-loopback
// origin is rejected (defends against a future external-source contentRef that
// happens to share the path segment).
const SHIM_URL_RE = /^https?:\/\/(?:127\.0\.0\.1|\[::1\]|localhost)(?::\d+)?\/live-shim\//
function isLiveShimUrl(contentRef: ContentRef | null): boolean {
  if (!contentRef) return false
  return SHIM_URL_RE.test(contentRef.url)
}

// Build a contentRef for BBC's master live URL from a shim-URL contentRef.
// Used by the auto-swap and the live_edge mode to restart mpv on the master.
function masterUrlContentRef(shimRef: ContentRef): ContentRef | null {
  const stationId = shimRef.stationId
  if (!stationId) return null
  return {
    ...shimRef,
    url: `${LIVE_HLS_BASE_URL_FOR_SWAP}/${stationId}.m3u8`,
  }
}

// Mirror of LIVE_HLS_BASE_URL in tier2MediaSelector.ts. We avoid an import
// loop here by hard-coding the same canonical UK Akamai base.
const LIVE_HLS_BASE_URL_FOR_SWAP =
  process.env.RADIOBOX_LIVE_HLS_BASE_URL
    ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks'

function maybeTriggerLiveShimReopen(): void {
  if (liveShimReopenInFlight) return
  if (!currentContentRef || !isLiveShimUrl(currentContentRef)) return
  if (currentState.state !== 'playing') return
  const d = currentState.duration
  const t = currentState.mediaTime
  if (typeof d !== 'number' || typeof t !== 'number') return
  // The "user is rewound mid-snapshot" case is implicit: when the playhead is
  // meaningfully behind the snapshot's live edge, (d - t) is large and the
  // trigger doesn't fire.
  if ((d - t) >= REOPEN_THRESHOLD_S) return
  void performLiveShimReopen('auto_swap')
}

async function seekLiveEdgeBody(): Promise<SeekResult> {
  if (currentState.state === 'idle' || currentState.state === 'stopped') {
    return { ok: false, error: { kind: 'no_active_live_playback' } }
  }
  if (!currentContentRef || !currentContentRef.stationId) {
    return { ok: false, error: { kind: 'no_active_live_playback' } }
  }
  if (!isLiveShimUrl(currentContentRef)) {
    // Already on the master live URL — no-op success.
    return { ok: true, swapped: false }
  }
  // On the shim — do the inline swap to master (we are already inside the
  // playbackSerial queue body via seekPlayback, so call internals directly).
  return shimToMasterInlineBody('live_edge')
}

async function shimToMasterInlineBody(reason: LiveShimReopenReason): Promise<SeekResult> {
  if (liveShimReopenInFlight) {
    return { ok: false, error: { kind: 'internal', message: 'shim swap already in flight' } }
  }
  if (!currentContentRef) {
    return { ok: false, error: { kind: 'no_active_live_playback' } }
  }
  const masterRef = masterUrlContentRef(currentContentRef)
  if (!masterRef) {
    return { ok: false, error: { kind: 'validation', message: 'no stationId on contentRef' } }
  }
  liveShimReopenInFlight = true
  const attrs: Record<string, unknown> = {
    reason,
    url_tier: currentContentRef.tier ?? currentContentRef.source,
  }
  if (currentContentRef.stationId) attrs.station_id = currentContentRef.stationId
  try {
    await withSpan('resolver.mpv.shim_to_live_swap', attrs, async () => {
      stopWatchdogTimer()
      await killMpvInternal('SIGTERM')
      await delay(WATCHDOG_RESPAWN_SETTLE_MS)
      await startPlaybackBody(masterRef, getAudioOut())
    })
    return { ok: true, swapped: true }
  } catch (err) {
    transitionTo('error', {
      reason: 'playback_stalled_repeatedly',
      message: `shim→live swap failed: ${err instanceof Error ? err.message : String(err)}`,
    })
    return { ok: false, error: { kind: 'internal', message: err instanceof Error ? err.message : String(err) } }
  } finally {
    liveShimReopenInFlight = false
  }
}

async function swapMasterToShimAndSeekBody(masterRef: ContentRef, positionS: number): Promise<SeekResult> {
  if (liveShimReopenInFlight) {
    return { ok: false, error: { kind: 'internal', message: 'shim swap already in flight' } }
  }
  if (!masterRef.stationId) {
    return { ok: false, error: { kind: 'validation', message: 'no stationId on contentRef' } }
  }
  const port = parseInt(process.env.PORT ?? '3000', 10)
  const shimRef: ContentRef = {
    ...masterRef,
    url: `http://127.0.0.1:${port}/live-shim/${masterRef.stationId}.m3u8`,
  }
  liveShimReopenInFlight = true
  const attrs: Record<string, unknown> = {
    reason: 'master_to_shim_seek',
    url_tier: masterRef.tier ?? masterRef.source,
    station_id: masterRef.stationId,
    position_s: positionS,
  }
  try {
    let rewoundS = positionS
    await withSpan('resolver.mpv.master_to_shim_seek', attrs, async () => {
      stopWatchdogTimer()
      await killMpvInternal('SIGTERM')
      await delay(WATCHDOG_RESPAWN_SETTLE_MS)
      await startPlaybackBody(shimRef, getAudioOut())
      // Wait briefly for mpv to report duration of the shim manifest (it parses
      // the playlist on open). Then issue an absolute seek to (duration - positionS).
      const waitStart = Date.now()
      while (Date.now() - waitStart < 5000) {
        if (typeof currentState.duration === 'number' && currentState.duration > 0) break
        await delay(100)
      }
      const d = currentState.duration
      if (typeof d !== 'number' || d <= 0) {
        throw new Error('shim manifest duration not reported after spawn')
      }
      const target = Math.max(0, d - positionS)
      // If positionS is beyond the snapshot extent, target clamps to 0 and we
      // report the actual rewound distance.
      rewoundS = d - target
      await sendIpcCommand({ command: ['seek', target, 'absolute'] })
    })
    return { ok: true, rewoundS, swapped: true }
  } catch (err) {
    return { ok: false, error: { kind: 'internal', message: err instanceof Error ? err.message : String(err) } }
  } finally {
    liveShimReopenInFlight = false
  }
}

async function performLiveShimReopen(reason: LiveShimReopenReason): Promise<void> {
  if (liveShimReopenInFlight) return
  if (!currentContentRef || !isLiveShimUrl(currentContentRef)) return
  const masterRef = masterUrlContentRef(currentContentRef)
  if (!masterRef) return
  liveShimReopenInFlight = true
  const attrs: Record<string, unknown> = {
    reason,
    url_tier: currentContentRef.tier ?? currentContentRef.source,
  }
  if (currentContentRef.stationId) attrs.station_id = currentContentRef.stationId

  try {
    // Proactive auto_swap: pre-validate the master URL with HEAD before
    // killing the still-playing shim. If BBC is unreachable, the swap is
    // aborted and the shim keeps playing — the natural EOF retry path
    // (handleEofReached → reason='watchdog_eof_retry') will try again later.
    // For explicit live_edge (user requested) and watchdog_eof_retry (mpv
    // already at EOF) we commit unconditionally.
    if (reason === 'auto_swap') {
      const probeOk = await probeMasterReachable(masterRef.url)
      if (!probeOk) {
        return
      }
    }

    await playbackSerial(async () => {
      await withSpan('resolver.mpv.shim_to_live_swap', attrs, async () => {
        stopWatchdogTimer()
        await killMpvInternal('SIGTERM')
        await delay(WATCHDOG_RESPAWN_SETTLE_MS)
        // Restart on BBC's master live URL — natural HLS sliding-window live,
        // no EOF concerns.
        await startPlaybackBody(masterRef, getAudioOut())
      })
    })
  } catch (err) {
    // Per spec ("Auto-swap failure is retried once before surfacing as a stall"),
    // a failed swap surfaces via the existing watchdog error path.
    transitionTo('error', {
      reason: 'playback_stalled_repeatedly',
      message: `shim→live swap failed: ${err instanceof Error ? err.message : String(err)}`,
    })
  } finally {
    liveShimReopenInFlight = false
  }
}

// Light HEAD probe with a tight timeout. Used by the proactive auto-swap to
// avoid killing the playing shim when BBC is transiently unreachable. The
// override seam lets unit tests bypass real network.
let _probeMasterReachableOverride: ((url: string) => Promise<boolean>) | null = null
async function probeMasterReachable(url: string): Promise<boolean> {
  if (_probeMasterReachableOverride) return _probeMasterReachableOverride(url)
  try {
    const ctrl = new AbortController()
    const t = setTimeout(() => ctrl.abort(), 3000)
    const r = await fetch(url, { method: 'HEAD', signal: ctrl.signal })
    clearTimeout(t)
    return r.ok
  } catch {
    return false
  }
}
export function __setProbeMasterReachableForTests(fn: ((url: string) => Promise<boolean>) | null): void {
  _probeMasterReachableOverride = fn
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
  // Release the output device on pause for any real sink (alsa, pipewire) so a
  // live HLS stream stops holding it; `null` has nothing to release.
  if (audioOut !== 'null') {
    commands.push(['set_property', 'ao', 'null'])
  }
  return commands
}

export function buildUnpauseIpcCommands(audioOut: string): Array<Array<string | boolean>> {
  const commands: Array<Array<string | boolean>> = []
  // Restore the real output (alsa or pipewire) before unpausing.
  if (audioOut !== 'null') {
    commands.push(['set_property', 'ao', audioOut])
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

/**
 * Identify resolved live-radio HLS targets so we can opt them into
 * mpv's ffmpeg-demuxer reconnect flag set. Live-radio Tier 2 streams
 * are long-lived Akamai HLS manifests where the watchdog stall
 * threshold is the only safety net; transparent ffmpeg reconnects
 * cover the common keep-alive-closure case before the watchdog fires.
 */
export function isLiveRadioHls(contentRef: ContentRef): boolean {
  if (contentRef.tier !== 'tier2') return false
  let pathname: string
  try {
    pathname = new URL(contentRef.url).pathname
  } catch {
    pathname = contentRef.url
  }
  return pathname.toLowerCase().endsWith('.m3u8')
}

// mpv parses --demuxer-lavf-o as a comma-separated key=value list; values that
// themselves contain commas (e.g. reconnect_on_http_error=4xx,5xx) trip the
// parser. --demuxer-lavf-o-append takes a single key=value per occurrence and
// lets the value carry commas, so we use one flag per AVOption.
//
// multiple_requests=0 is the load-bearing option for Akamai's keep-alive
// timeout: it disables HTTP/1.1 persistent connection reuse, so each HLS
// segment fetch opens a fresh TCP+TLS connection. The CDN's idle-FIN can no
// longer leave mpv with a half-closed socket to reuse on the next segment
// (the failure mode that drove the watchdog to fire every ~2-4 min on the
// pre-fix soak). Cost is one TCP+TLS handshake per 6s segment (~200-500ms),
// which is amortised across the segment duration.
//
// rw_timeout=4000000 (4s) stays as a backstop in case a fresh connection
// itself stalls (e.g., gluetun reconnect, CDN edge issue): a 4-second read
// timeout (under the 6s watchdog threshold) lets ffmpeg's
// reconnect_on_network_error path fire in-process before the watchdog has
// to kill mpv.
//
// reconnect_at_eof=1 is INTENTIONALLY OMITTED: every HLS segment ends in EOF
// by design, so enabling it makes ffmpeg endlessly re-fetch the same URL
// inside each segment (verified on UTM 2026-05-09: "Will reconnect at 236 in
// 0/1/3 seconds, error=End of file" → HLS demuxer collapses with
// `parse_playlist error Immediate exit requested`).
const LIVE_RADIO_RECONNECT_FLAGS = [
  '--demuxer-lavf-o-append=reconnect=1',
  '--demuxer-lavf-o-append=reconnect_streamed=1',
  '--demuxer-lavf-o-append=reconnect_delay_max=5',
  '--demuxer-lavf-o-append=reconnect_on_network_error=1',
  '--demuxer-lavf-o-append=reconnect_on_http_error=4xx,5xx',
  '--demuxer-lavf-o-append=rw_timeout=4000000',
  '--demuxer-lavf-o-append=multiple_requests=0',
] as const

export function buildMpvArgs(
  contentRef: ContentRef,
  audioOut: string,
  cookieHeader?: string,
  audioDevice?: string | null,
  opts?: { startAtPercent?: number; startAtSeconds?: number; targetSink?: string },
): string[] {
  const args = [
    '--no-video',
    '--idle=once',
    // --no-terminal suppresses mpv's TTY-style cache-status spam on stderr
    // (`A: 00:00:01 / 00:00:19 (10%) Cache: 17s/1MB`, ~12 lines/s × ~100 B).
    // Without it, the OS pipe buffer fills in ~50 s and mpv blocks on the
    // next write(2), freezing the demuxer thread — visually identical to a
    // network stall, and the actual root cause of the every-2-to-4-min
    // watchdog respawns observed on the 2026-05-09 Pi soak.
    '--no-terminal',
    `--input-ipc-server=${IPC_SOCKET_PATH}`,
    `--ao=${audioOut}`,
  ]

  if (audioOut === 'alsa' && audioDevice && audioDevice.length > 0) {
    args.push(`--audio-device=alsa/${audioDevice}`)
  }

  // pipewire-airplay-zones: pin mpv to the active zone's sink so content lands
  // there from the first sample. The pw-metadata retarget verb does not move a
  // running mpv on this WirePlumber stack, so the sink is chosen at launch (and
  // re-chosen on every respawn, including a zone switch). No targetSink ⇒ mpv
  // autoconnects to the default sink (kitchen) as before.
  if (audioOut === 'pipewire' && opts?.targetSink) {
    args.push(`--audio-device=pipewire/${opts.targetSink}`)
  }

  if (cookieHeader && shouldAttachCookieHeader(contentRef)) {
    args.push(`--http-header-fields=Cookie: ${cookieHeader}`)
  }

  if (isLiveRadioHls(contentRef)) {
    args.push(...LIVE_RADIO_RECONNECT_FLAGS)
  }

  // --start=N% positions mpv at N% of the content duration at open time.
  // Used by the live-shim reopen to land near the live edge of the new snapshot.
  if (opts?.startAtPercent !== undefined) {
    args.push(`--start=${opts.startAtPercent}%`)
  }

  // Absolute resume position (seconds) — used when a zone switch respawns
  // on-demand content so it resumes near where it was, not from the top.
  if (opts?.startAtSeconds !== undefined) {
    args.push(`--start=${opts.startAtSeconds}`)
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
    settlePendingIpcResponse(responseId, event.error, event.data)
  }
}

function settlePendingIpcResponse(responseId: number, error?: string, data?: unknown): void {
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

  if (newState === 'playing') {
    if (oldState !== 'playing') startWatchdogTimer()
  } else {
    stopWatchdogTimer()
  }
}

// ── Process Management ───────────────────────────────────────────────────────

/**
 * Internal kill helper — the no-queue body of the current kill logic.
 *
 * MUST be called from inside `playbackSerial` (see No-reentrancy rule at the
 * top of the file). Used by `performWatchdogRespawn` (§2.2) and
 * `runSpawnTimeoutTeardown` (§2.4) which are already inside a queued body.
 * External callers and callers outside a queued body MUST use `killMpv`
 * (the public-ish entry point below) instead.
 *
 * Both this function and `killMpv` consult `_killMpvOverride` so the
 * `__setKillMpvForTests` seam works in both code paths.
 */
async function killMpvInternal(signal: 'SIGTERM' | 'SIGKILL' = 'SIGTERM'): Promise<void> {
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
async function killMpv(signal: 'SIGTERM' | 'SIGKILL' = 'SIGTERM'): Promise<void> {
  return killMpvInternal(signal)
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
    // Use killMpvInternal (no-queue) because we're already inside the queue.
    await killMpvInternal('SIGTERM')
    transitionTo('error', {
      reason: 'playback_failed_to_start',
      message: 'mpv did not start playback within 15s',
    })
  })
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
function attachMpvOutputCapture(child: ChildProcess, ref: ContentRef): void {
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
      mpv_line: line,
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

async function sendIpcCommand(command: Record<string, unknown>): Promise<void> {
  if (_sendIpcCommandOverride) return _sendIpcCommandOverride(command)
  return sendIpcCommandReal(command)
}

async function getMpvProperty<T>(property: string): Promise<T | null> {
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
 * Test seam: set currentContentRef so performWatchdogRespawn does not
 * short-circuit on `if (!currentContentRef) return`.
 */
export function __setContentRefForTests(ref: ContentRef | null): void {
  currentContentRef = ref
}

/**
 * Test seam: install a fake mpv process so duck/restore reach past the
 * `mpv_not_running` guard (no real audio device needed). Pass null to clear.
 */
export function __setMpvProcessForTests(fake: { exitCode: number | null } | null): void {
  mpvProcess = fake as unknown as ChildProcess | null
}

/**
 * Test seam: direct access to performWatchdogRespawn for concurrency tests.
 * Not part of the public API surface.
 */
export const __performWatchdogRespawnForTests = (
  decision: Extract<WatchdogDecision, { kind: 'respawn' }>,
): Promise<void> => performWatchdogRespawn(decision)

/**
 * Test seam: direct access to runSpawnTimeoutTeardown for concurrency tests.
 * Not part of the public API surface.
 */
export const __runSpawnTimeoutTeardownForTests = (): Promise<void> => runSpawnTimeoutTeardown()

/**
 * Test seams for the live-shim reopen path. Tests fire property-change handlers
 * directly to avoid depending on real mpv IPC events; the trigger logic and EOF
 * branching are exercised through these handles.
 */
export function __triggerHandlePlaybackTimeChangeForTests(value: number): void {
  handlePlaybackTimeChange(value)
}
export function __triggerHandleDurationChangeForTests(value: number): void {
  handleDurationChange(value)
}
export function __triggerHandleEofReachedForTests(value: boolean): void {
  handleEofReached(value)
}
export const __performLiveShimReopenForTests = (reason: LiveShimReopenReason): Promise<void> =>
  performLiveShimReopen(reason)
export function __getLiveShimReopenInFlightForTests(): boolean {
  return liveShimReopenInFlight
}
export function __resetLiveShimReopenStateForTests(): void {
  liveShimReopenInFlight = false
  currentState = { ...currentState, mediaTime: undefined, duration: null }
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

async function startPlaybackBody(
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
  mpvProcess = spawn('mpv', args, {
    stdio: ['ignore', 'pipe', 'pipe'],
  })

  // Drain mpv stdout/stderr and surface each line as a structured log entry.
  // Otherwise the OS pipe buffer fills and back-pressures mpv; worse, we lose
  // the HLS demuxer warnings that explain *why* a stream stalled. Each line
  // gets a `mpv_pid` and `mpv_url_tier` so we can correlate with respawn spans.
  attachMpvOutputCapture(mpvProcess, contentRef)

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

export async function duckPlayback(deltaDb: number): Promise<DuckResult> {
  return playbackSerial(() => duckPlaybackBody(deltaDb))
}

async function duckPlaybackBody(deltaDb: number): Promise<DuckResult> {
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

export async function restorePlayback(): Promise<RestoreResult> {
  return playbackSerial(() => restorePlaybackBody())
}

async function restorePlaybackBody(): Promise<RestoreResult> {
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

// ── Seek ─────────────────────────────────────────────────────────────────────

export type SeekMode =
  | 'absolute'
  | 'relative_back_from_live'
  | 'live_edge'
  | 'relative_on_demand'
  | 'relative_within_buffer'

export interface SeekResult {
  ok: boolean
  rewoundS?: number
  positionS?: number
  // Set when the seek involved a kill+restart (master ↔ shim URL swap).
  swapped?: boolean
  /** `'begin' | 'end' | null` for `relative_on_demand` clamp signal. */
  clamped?: 'begin' | 'end' | null
  /** Set by `relative_within_buffer` to indicate live forward outcome. */
  status?: 'seeked' | 'at_live_edge' | 'swapped_to_live'
  error?: { kind: 'seek_out_of_buffer' | 'no_active_playback' | 'no_active_live_playback' | 'wrong_kind' | 'validation' | 'internal'; bufferedS?: number; message?: string; expected?: string }
}

export async function seekPlayback(
  positionS: number | undefined,
  mode: SeekMode,
  deltaS?: number,
): Promise<SeekResult> {
  return playbackSerial(() => seekPlaybackBody(positionS, mode, deltaS))
}

/** Test seam: call seekPlaybackBody directly, bypassing the playbackSerial queue. */
export const __seekPlaybackBodyForTests = seekPlaybackBody

async function seekPlaybackBody(
  positionS: number | undefined,
  mode: SeekMode,
  deltaS?: number,
): Promise<SeekResult> {
  // live_edge handles its own state-eligibility check below.
  if (mode === 'live_edge') {
    return seekLiveEdgeBody()
  }

  // Time-based relative seek on BBC on-demand content.
  // Resolver does the arithmetic + clamping; orchestrator sends ±delta_s only.
  if (mode === 'relative_on_demand') {
    if (currentState.state === 'idle' || currentState.state === 'stopped') {
      return { ok: false, error: { kind: 'no_active_playback' } }
    }
    if (currentContentRef && (currentContentRef.stationId || isLiveShimUrl(currentContentRef))) {
      return { ok: false, error: { kind: 'wrong_kind', expected: 'on_demand' } }
    }
    if (typeof deltaS !== 'number') {
      return { ok: false, error: { kind: 'validation', message: 'delta_s required' } }
    }
    const timePos = await getMpvProperty<number>('time-pos')
    const duration = await getMpvProperty<number>('duration')
    if (typeof timePos !== 'number' || typeof duration !== 'number') {
      // IPC unavailable — accept optimistically without clamp signal.
      await sendIpcCommand({ command: ['seek', deltaS, 'relative'] })
      return { ok: true, clamped: null }
    }
    const raw = timePos + deltaS
    // Clamp at [0, duration - 2] to avoid mpv auto-advance on forward seeks.
    const upper = Math.max(0, duration - 2)
    let clamped: 'begin' | 'end' | null = null
    if (raw < 0) clamped = 'begin'
    else if (raw >= duration) clamped = 'end'
    const target = Math.min(Math.max(raw, 0), upper)
    await sendIpcCommand({ command: ['seek', target, 'absolute'] })
    return { ok: true, positionS: target, clamped }
  }

  // Time-based relative seek on BBC live radio (sliding-buffer shim).
  // Negative delta → delegates to relative_back_from_live path below.
  // Positive delta → forward seek into shim buffer with auto-swap to master
  // at the live edge.
  if (mode === 'relative_within_buffer') {
    if (currentState.state === 'idle' || currentState.state === 'stopped') {
      return { ok: false, error: { kind: 'no_active_live_playback' } }
    }
    if (!currentContentRef || !currentContentRef.stationId) {
      return { ok: false, error: { kind: 'no_active_live_playback' } }
    }
    if (typeof deltaS !== 'number') {
      return { ok: false, error: { kind: 'validation', message: 'delta_s required' } }
    }

    // Negative delta = rewind: reuse the existing back-from-live path. We
    // synthesise positionS = -deltaS and recurse internally rather than
    // letting the caller juggle two modes.
    if (deltaS < 0) {
      const result = await seekPlaybackBody(-deltaS, 'relative_back_from_live')
      if (result.ok) {
        return { ok: true, status: 'seeked', rewoundS: result.rewoundS }
      }
      return result
    }

    // Zero or positive delta on live.
    if (deltaS === 0) {
      return { ok: true, status: 'seeked' }
    }

    // Forward: branch on whether mpv is on the shim or the master URL.
    if (!isLiveShimUrl(currentContentRef)) {
      // On master live URL: already at the edge, forward is meaningless.
      return { ok: true, status: 'at_live_edge' }
    }

    // On the shim. Check headroom forward via demuxer-cache-state.seekable-ranges.
    const cacheState = await getMpvProperty<{ 'seekable-ranges'?: Array<{ start: number, end: number }> }>('demuxer-cache-state')
    const ranges = cacheState?.['seekable-ranges']
    const timePos = await getMpvProperty<number>('time-pos')
    if (Array.isArray(ranges) && ranges.length > 0 && typeof timePos === 'number') {
      const latestEnd = Math.max(...ranges.map(r => r.end))
      const availableForward = latestEnd - timePos
      if (deltaS >= availableForward) {
        // Forward seek would land at/past the live edge → swap to master.
        const swapResult = await shimToMasterInlineBody('live_edge')
        if (swapResult.ok) {
          return { ok: true, status: 'swapped_to_live' }
        }
        return swapResult
      }
      await sendIpcCommand({ command: ['seek', deltaS, 'relative'] })
      const after = await getMpvProperty<number>('time-pos')
      return { ok: true, status: 'seeked', positionS: typeof after === 'number' ? after : undefined }
    }

    // IPC unavailable — accept optimistically.
    await sendIpcCommand({ command: ['seek', deltaS, 'relative'] })
    return { ok: true, status: 'seeked' }
  }

  if (currentState.state === 'idle' || currentState.state === 'stopped') {
    return { ok: false, error: { kind: 'no_active_playback' } }
  }

  if (typeof positionS !== 'number') {
    return { ok: false, error: { kind: 'validation', message: 'position_s required' } }
  }

  if (mode === 'absolute') {
    await sendIpcCommand({ command: ['seek', positionS, 'absolute'] })
    return { ok: true, positionS }
  }

  // mode === 'relative_back_from_live'.
  // Per D9, if mpv is currently on BBC's master live URL (live mode), we swap
  // to the shim URL first and seek into the snapshot. Subsequent rewinds
  // (already on shim) are pure IPC seeks below.
  if (currentContentRef && currentContentRef.stationId && !isLiveShimUrl(currentContentRef)) {
    return swapMasterToShimAndSeekBody(currentContentRef, positionS)
  }

  // On the shim URL: the manifest is VOD-shaped (`seekable: true`, finite
  // `duration`), so the whole [0, duration] range is reachable regardless of
  // what `seekable-ranges` reports (which is mpv's RAM cache, typically a
  // narrow window around the current position). Headroom is `time-pos`.
  const seekable = await getMpvProperty<boolean>('seekable')
  const timePosVod = await getMpvProperty<number>('time-pos')
  if (seekable === true && typeof timePosVod === 'number') {
    if (positionS > timePosVod) {
      return { ok: false, error: { kind: 'seek_out_of_buffer', bufferedS: timePosVod } }
    }
    await sendIpcCommand({ command: ['seek', -positionS, 'relative'] })
    return { ok: true, rewoundS: positionS }
  }

  // relative_back_from_live: determine how far back the manifest's seekable
  // window extends and refuse a seek that targets outside it.
  //
  // We consult `demuxer-cache-state.seekable-ranges` (the manifest's true
  // seekable extent) rather than `demuxer-cache-time` (the RAM-resident
  // demuxer cache, which both undercounts the playlist's reachable range —
  // returning 30s for a 6h shim — and over-promises for VOD content with
  // sparse-but-large playlists).
  //
  // earliest seekable start: Math.min over ranges[].start
  // available backward headroom: time-pos - earliest_seekable_start
  const cacheState = await getMpvProperty<{ 'seekable-ranges'?: Array<{ start: number, end: number }> }>('demuxer-cache-state')
  const ranges = cacheState?.['seekable-ranges']
  let availableBack: number | null = null
  if (Array.isArray(ranges) && ranges.length > 0) {
    const timePos = await getMpvProperty<number>('time-pos')
    if (timePos !== null) {
      const earliestStart = Math.min(...ranges.map(r => r.start))
      availableBack = timePos - earliestStart
    }
  }

  // If headroom is known and the request exceeds it, refuse without attempting
  // the seek. Headroom unknown (null) → fall through to the speculative seek +
  // post-check path (handles null-audio / IPC-disconnected modes).
  if (availableBack !== null && positionS > availableBack) {
    return { ok: false, error: { kind: 'seek_out_of_buffer', bufferedS: availableBack } }
  }

  // Cache headroom unknown (IPC not connected / null-audio) or request fits —
  // attempt the seek.
  const beforePos = await getMpvProperty<number>('playback-time')
  await sendIpcCommand({ command: ['seek', -positionS, 'relative'] })
  const afterPos = await getMpvProperty<number>('playback-time')

  // Verify the seek landed close to where we asked. If mpv clamped it (i.e.
  // the actual rewind is substantially less than requested), the request
  // exceeded the live buffer. Restore to live edge and report the failure.
  if (beforePos !== null && afterPos !== null) {
    const actuallyRewound = beforePos - afterPos
    if (actuallyRewound < positionS * 0.8) {
      // Seek was clamped — restore to live edge
      await sendIpcCommand({ command: ['seek', 0, 'absolute-percent+exact'] })
      return { ok: false, error: { kind: 'seek_out_of_buffer', bufferedS: actuallyRewound } }
    }
    return { ok: true, rewoundS: actuallyRewound }
  }

  // IPC unavailable (null-audio mode): accept the seek optimistically
  return { ok: true, rewoundS: positionS }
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

// ── Host ALSA mixer volume control ────────────────────────────────────────────

export { setHostVolume, setHostVolumeAbsolute, VolumeHostResult } from './hostVolume.js'
