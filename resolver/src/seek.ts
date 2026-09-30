// Seek arithmetic and mode dispatch for /seek: absolute, on-demand relative,
// live sliding-buffer relative, and the shim↔master swap delegations.
// Extracted verbatim from playback.ts (decompose-oversized-source-files); the
// public `seekPlayback` entry point stays there and wraps this body in the
// playback serial queue.

import {
  currentState,
  currentContentRef,
} from './playback.js'
import { isLiveShimUrl } from './liveShim.js'
import {
  seekLiveEdgeBody,
  shimToMasterInlineBody,
  swapMasterToShimAndSeekBody,
} from './liveShimReopen.js'
import { sendIpcCommand, getMpvProperty } from './mpvIpc.js'
import { seekBookedRespawn } from './watchdogRespawn.js'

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

/** Test seam: call seekPlaybackBody directly, bypassing the playbackSerial queue. */
export const __seekPlaybackBodyForTests = seekPlaybackBody

export async function seekPlaybackBody(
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
    // A booked stall respawn plays next: move it (no duration to clamp at the end).
    let bookedClamp: 'begin' | null = null
    const booked = seekBookedRespawn((s) => {
      if (s + deltaS < 0) bookedClamp = 'begin'
      return Math.max(s + deltaS, 0)
    })
    if (booked !== null) return { ok: true, positionS: booked, clamped: bookedClamp }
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
    // On-demand: a booked stall respawn plays next, so move it (live rejoins the edge).
    const onDemand = currentContentRef && !currentContentRef.stationId && !isLiveShimUrl(currentContentRef)
    if (onDemand && seekBookedRespawn(() => positionS) !== null) return { ok: true, positionS }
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
