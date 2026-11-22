import { withSpan } from './span.js'
import { getState } from './playback.js'

/**
 * Wait for mpv to actually advance `playback-time`, not just go non-idle.
 *
 * The gate succeeds when we observe two cached `mediaTime` samples that are
 * ≥ 0.5s apart within `timeoutMs` of wall clock; sampled at 100 ms.
 * On timeout we emit `attrs.reason: "no_playback_time_advance"` and treat it
 * as an `error` state for the caller. State-side terminals (`error`, `idle`)
 * short-circuit immediately as they did before.
 */
export const FIRST_PLAYING_POLL_MS = 100
export const FIRST_PLAYING_MIN_DELTA = 0.5
export const FIRST_PLAYING_TIMEOUT_MS = 10_000

export interface FirstPlayingSnapshotInput {
  state: string
  mediaTime?: number | null
  title?: string
  startedAt?: string
}

export type FirstPlayingDecision =
  | { kind: 'terminal'; state: string; title?: string; startedAt?: string }
  | { kind: 'pending' }
  | { kind: 'satisfied'; title?: string; startedAt?: string }

/**
 * Pure decision step for one polling tick of the first-playing gate. Tracks
 * the first observed mediaTime via `tracker.firstSample`; returns 'satisfied'
 * once a later sample is ≥ FIRST_PLAYING_MIN_DELTA past the first.
 */
export function evaluateFirstPlayingSnapshot(
  snapshot: FirstPlayingSnapshotInput,
  tracker: { firstSample: number | null },
): FirstPlayingDecision {
  if (snapshot.state === 'error' || snapshot.state === 'idle') {
    return { kind: 'terminal', state: snapshot.state, title: snapshot.title, startedAt: snapshot.startedAt }
  }
  const mediaTime = typeof snapshot.mediaTime === 'number' ? snapshot.mediaTime : null
  if (mediaTime !== null) {
    if (tracker.firstSample === null) {
      tracker.firstSample = mediaTime
    } else if (mediaTime - tracker.firstSample >= FIRST_PLAYING_MIN_DELTA) {
      return { kind: 'satisfied', title: snapshot.title, startedAt: snapshot.startedAt }
    }
  }
  return { kind: 'pending' }
}

export async function waitForPlayingOrError(timeoutMs: number): Promise<{ state: string; title?: string; startedAt?: string }> {
  const spanAttrs: Record<string, unknown> = { timeout_ms: timeoutMs, poll_count: 0 }
  return withSpan('resolver.mpv.first_playing', spanAttrs, async () => {
    let pollCount = 0
    const tracker = { firstSample: null as number | null }
    const start = Date.now()
    while (Date.now() - start < timeoutMs) {
      const state = getState()
      const decision = evaluateFirstPlayingSnapshot(state, tracker)
      if (decision.kind === 'terminal') {
        spanAttrs.poll_count = pollCount
        return { state: decision.state, title: decision.title, startedAt: decision.startedAt }
      }
      if (decision.kind === 'satisfied') {
        spanAttrs.poll_count = pollCount
        return { state: 'playing', title: decision.title, startedAt: decision.startedAt }
      }

      await new Promise(r => setTimeout(r, FIRST_PLAYING_POLL_MS))
      pollCount++
    }
    spanAttrs.poll_count = pollCount
    spanAttrs.reason = 'no_playback_time_advance'
    const s = getState()
    // Timed out without observing real playback-time advance. Treat as error so
    // /play surfaces this rather than reporting a misleading 200 OK.
    return { state: 'error', title: s.title, startedAt: s.startedAt }
  }, { okWhen: () => spanAttrs.reason !== 'no_playback_time_advance' })
}
