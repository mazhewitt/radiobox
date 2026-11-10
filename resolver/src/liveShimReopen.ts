// Live-shim ↔ master-live reopen/swap machinery: the auto-swap trigger, the
// three swap bodies used by /seek, the proactive reopen, and the master-URL
// reachability probe. Extracted verbatim from playback.ts
// (decompose-oversized-source-files); the URL predicates and the reopen
// threshold they read live in ./liveShim.ts.

import { setTimeout as delay } from 'node:timers/promises'
import { withSpan } from './span.js'
import { playbackSerial } from './serial.js'
import { stopWatchdogTimer, resetWatchdogLedger } from './watchdog.js'
import { WATCHDOG_RESPAWN_SETTLE_MS } from './watchdogRespawn.js'
import {
  liveShimEndZoneS,
  isLiveShimUrl,
  masterUrlContentRef,
  type LiveShimReopenReason,
} from './liveShim.js'
import {
  currentState,
  currentContentRef,
  transitionTo,
  getAudioOut,
  setCurrentStateInternal,
  type ContentRef,
} from './playback.js'
import { liveFeedOfUrl } from './tiers/tier2MediaSelector.js'
import { liveShimUrl } from './urls.js'
import { killMpvInternal } from './mpvProcess.js'
import { startPlaybackBody, settleFailedReplacement, isSessionPaused, lastSpawnStartFromEndSeconds } from './spawnPlayback.js'
import type { SeekResult } from './seek.js'
import { errorMessage, fetchWithTimeout } from './fetchUtil.js'
import { behindLiveS, BEHIND_LIVE_MIN_S } from './pauseResume.js'

export let liveShimReopenInFlight: boolean = false

export function maybeTriggerLiveShimReopen(): void {
  if (liveShimReopenInFlight) return
  if (!currentContentRef || !isLiveShimUrl(currentContentRef)) return
  if (currentState.state !== 'playing') return
  const d = currentState.duration
  const t = currentState.mediaTime
  if (typeof d !== 'number' || typeof t !== 'number') return
  // The "user is rewound mid-snapshot" case is implicit: when the playhead is
  // meaningfully behind the snapshot's live edge, (d - t) is large and the
  // trigger doesn't fire. The zone shrinks for a short rewind, so it plays
  // before the swap instead of swapping on placement (liveShimEndZoneS).
  if ((d - t) >= liveShimEndZoneS(lastSpawnStartFromEndSeconds())) return
  void performLiveShimReopen('auto_swap')
}

// ── Row H: a swap keeps a paused session paused ─────────────────────────────
// openspec/changes/resolver-playback-pause-and-respawn-fixes: every swap here
// spawns its replacement paused, output released (`--pause --ao=null`, as
// row G's reroute does), when the session is paused (isSessionPaused, read
// before the kill). Once it loads, `/state` is `paused` (mpvEvents), and
// /unpause resumes it in place, even while it is still `loading` (pauseResume).

const PAUSED_LOAD_WAIT_MS = 5000

function pausedSpawnOpts(paused: boolean): { paused: true } | undefined {
  return paused ? { paused: true } : undefined
}

/**
 * A paused swap /seek answers once its replacement has loaded paused. Bounded
 * (as the rewind's duration wait is), because we hold the playback queue and
 * the spawn-to-playing teardown needs it: a replacement still `loading` after
 * this is answered anyway, and a /unpause then still resumes it.
 */
async function awaitPausedReplacementLoaded(): Promise<void> {
  const waitStart = Date.now()
  while (currentState.state === 'loading' && Date.now() - waitStart < PAUSED_LOAD_WAIT_MS) {
    await delay(100)
  }
}

export async function seekLiveEdgeBody(): Promise<SeekResult> {
  if (currentState.state === 'idle' || currentState.state === 'stopped') {
    return { ok: false, error: { kind: 'no_active_live_playback' } }
  }
  if (!currentContentRef || !currentContentRef.stationId) {
    return { ok: false, error: { kind: 'no_active_live_playback' } }
  }
  if (!isLiveShimUrl(currentContentRef)) {
    // On the master live URL. At the live edge that is a no-op success; but a
    // session resumed after a pause plays from mpv's buffer, the length of the
    // pause behind live, and has to be respawned to get back to the edge
    // (live-resume-where-paused).
    if (behindLiveS() < BEHIND_LIVE_MIN_S) return { ok: true, swapped: false }
  }
  // On the shim, or behind live on the master: respawn on the master (we are
  // already inside the playbackSerial queue body via seekPlayback, so call
  // internals directly).
  return shimToMasterInlineBody('live_edge')
}

export async function shimToMasterInlineBody(reason: LiveShimReopenReason): Promise<SeekResult> {
  if (liveShimReopenInFlight) {
    return { ok: false, error: { kind: 'internal', message: 'shim swap already in flight' } }
  }
  if (!currentContentRef) {
    return { ok: false, error: { kind: 'no_active_live_playback' } }
  }
  // A session already on the master (behind live after a pause) is respawned
  // on the URL it has: that carries its feed, where a shim URL carries it as
  // `?feed=` for masterUrlContentRef to read back.
  const onShim = isLiveShimUrl(currentContentRef)
  const masterRef = onShim ? masterUrlContentRef(currentContentRef) : currentContentRef
  if (!masterRef || !masterRef.stationId) {
    return { ok: false, error: { kind: 'validation', message: 'no stationId on contentRef' } }
  }
  liveShimReopenInFlight = true
  const attrs: Record<string, unknown> = {
    reason,
    url_tier: currentContentRef.tier ?? currentContentRef.source,
  }
  if (currentContentRef.stationId) attrs.station_id = currentContentRef.stationId
  if (!onShim) {
    attrs.from = 'master_behind_live'
    attrs.behind_live_s = behindLiveS()
  }
  const paused = isSessionPaused()
  try {
    await withSpan('resolver.mpv.shim_to_live_swap', attrs, async () => {
      stopWatchdogTimer()
      await killMpvInternal('SIGTERM')
      await delay(WATCHDOG_RESPAWN_SETTLE_MS)
      await startPlaybackBody(masterRef, getAudioOut(), pausedSpawnOpts(paused))
      if (paused) await awaitPausedReplacementLoaded()
    })
    return { ok: true, swapped: true }
  } catch (err) {
    transitionTo('error', {
      reason: 'playback_stalled_repeatedly',
      message: `${onShim ? 'shim→live swap' : 'behind-live master respawn'} failed: ${errorMessage(err)}`,
    })
    return { ok: false, error: { kind: 'internal', message: errorMessage(err) } }
  } finally {
    liveShimReopenInFlight = false
  }
}

export async function swapMasterToShimAndSeekBody(masterRef: ContentRef, positionS: number): Promise<SeekResult> {
  if (liveShimReopenInFlight) {
    return { ok: false, error: { kind: 'internal', message: 'shim swap already in flight' } }
  }
  if (!masterRef.stationId) {
    return { ok: false, error: { kind: 'validation', message: 'no stationId on contentRef' } }
  }
  // Carry the session's feed on the shim URL so the shim endpoint and every
  // later swap back to master stay on the feed this session was resolved with
  // (degraded sessions are on the WW base; see .scratch/bbc-vpn-uk-exit-blocked/03).
  // UK sessions get no query at all, so their URLs are unchanged.
  const shimRef: ContentRef = {
    ...masterRef,
    url: liveShimUrl(masterRef.stationId, liveFeedOfUrl(masterRef.url)),
  }
  liveShimReopenInFlight = true
  const attrs: Record<string, unknown> = {
    reason: 'master_to_shim_seek',
    url_tier: masterRef.tier ?? masterRef.source,
    station_id: masterRef.stationId,
    position_s: positionS,
  }
  const paused = isSessionPaused()
  try {
    let rewoundS = positionS
    await withSpan('resolver.mpv.master_to_shim_seek', attrs, async () => {
      // A user /seek's swap is a fresh attempt from here (rows F, I), even if
      // the shim then fails or reports no duration and the seek answers
      // ok:false; it supersedes any booked respawn.
      resetWatchdogLedger()
      stopWatchdogTimer()
      await killMpvInternal('SIGTERM')
      await delay(WATCHDOG_RESPAWN_SETTLE_MS)
      // The master's exit was a requested kill (row D): a shim that fails to
      // spawn must settle /state here, as this catch writes none.
      //
      // The target rides on the spawn (`--start=-positionS`): mpv applies it
      // whenever the manifest loads, so a slow shim delays the start but never
      // moves it. Seeking after a duration wait instead stranded the shim at
      // its oldest point, 6 h back, when the duration came late (prod
      // 2026-11-03, live-rewind-lands-on-target).
      await startPlaybackBody(shimRef, getAudioOut(), {
        startFromEndSeconds: positionS,
        ...(paused ? { paused: true } : {}),
      }).catch((err) => {
        settleFailedReplacement(err)
        throw err
      })
      // The duration only sets the reported rewind: mpv lands on the oldest
      // point when positionS exceeds the snapshot, so report the real
      // distance once known. Not known within the bound → report the request.
      const waitStart = Date.now()
      while (Date.now() - waitStart < 5000) {
        if (typeof currentState.duration === 'number' && currentState.duration > 0) break
        await delay(100)
      }
      const d = currentState.duration
      if (typeof d === 'number' && d > 0) rewoundS = Math.min(positionS, d)
      if (paused) await awaitPausedReplacementLoaded()
    })
    return { ok: true, rewoundS, swapped: true }
  } catch (err) {
    return { ok: false, error: { kind: 'internal', message: errorMessage(err) } }
  } finally {
    liveShimReopenInFlight = false
  }
}

export async function performLiveShimReopen(reason: LiveShimReopenReason): Promise<void> {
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
      // Read once the queue admits the swap: a /pause may have landed while
      // the auto-swap probed, or before an EOF retry (row H).
      const paused = isSessionPaused()
      await withSpan('resolver.mpv.shim_to_live_swap', attrs, async () => {
        stopWatchdogTimer()
        await killMpvInternal('SIGTERM')
        await delay(WATCHDOG_RESPAWN_SETTLE_MS)
        // Restart on BBC's master live URL — natural HLS sliding-window live,
        // no EOF concerns.
        await startPlaybackBody(masterRef, getAudioOut(), pausedSpawnOpts(paused))
      })
    })
  } catch (err) {
    // Per spec ("Auto-swap failure is retried once before surfacing as a stall"),
    // a failed swap surfaces via the existing watchdog error path.
    transitionTo('error', {
      reason: 'playback_stalled_repeatedly',
      message: `shim→live swap failed: ${errorMessage(err)}`,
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
    const r = await fetchWithTimeout(url, { method: 'HEAD', timeoutMs: 3000 })
    return r.ok
  } catch {
    return false
  }
}
export function __setProbeMasterReachableForTests(fn: ((url: string) => Promise<boolean>) | null): void {
  _probeMasterReachableOverride = fn
}

/**
 * Test seams for the live-shim reopen path. Tests fire property-change handlers
 * directly to avoid depending on real mpv IPC events; the trigger logic and EOF
 * branching are exercised through these handles.
 */
export const __performLiveShimReopenForTests = (reason: LiveShimReopenReason): Promise<void> =>
  performLiveShimReopen(reason)
export function __getLiveShimReopenInFlightForTests(): boolean {
  return liveShimReopenInFlight
}
export function __resetLiveShimReopenStateForTests(): void {
  liveShimReopenInFlight = false
  setCurrentStateInternal({ ...currentState, mediaTime: undefined, duration: null })
}
