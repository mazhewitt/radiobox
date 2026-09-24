// Pure live-radio feed decision, kept apart from vpn.ts's probe state so
// callers (the cascade) and tests that mock vpn.js still get the real rule.
import type { VpnReadiness } from './vpn.js'

// ── live-radio feed decision ─────────────────────────────────────────────────
//
// A `check_timeout` is a transient network failure, not a geo-block
// (.scratch/bbc-live-stall-recovery/03, decided 2026-09-23). Live radio keeps
// the UK feed through one while the last good GB answer is recent. Constants:
// N = 3 consecutive timeouts, 10 min recency window. A positive non-GB answer
// and `check_failed` keep the WW behaviour. The on-demand gate (`ensureVpnReady`)
// does not consult this and stays strict.

export const LIVE_TIMEOUT_GRACE_MS = 600_000
export const LIVE_TIMEOUT_MAX_CONSECUTIVE = 3

/** `probe_gb`: the probe said UK. `timeout_recent_gb`: the timeout override.
 *  `not_uk`: anything else. `uk_play_failed`: the /play fallback after an
 *  override-UK play failed (set by the cascade, never by `decideLiveFeed`). */
export type LiveFeedBasis = 'probe_gb' | 'timeout_recent_gb' | 'not_uk' | 'uk_play_failed'

export interface LiveFeedDecision {
  feed: 'uk' | 'ww'
  degraded: boolean
  basis: LiveFeedBasis
}

export function decideLiveFeed(
  readiness: VpnReadiness,
  lastGoodGbAt: number | null,
  timeoutsInARow: number,
  nowMs: number,
): LiveFeedDecision {
  if (readiness.connected && readiness.detected_country === 'GB') {
    return { feed: 'uk', degraded: false, basis: 'probe_gb' }
  }
  if (
    readiness.reason === 'check_timeout'
    && lastGoodGbAt !== null
    && nowMs - lastGoodGbAt <= LIVE_TIMEOUT_GRACE_MS
    && timeoutsInARow < LIVE_TIMEOUT_MAX_CONSECUTIVE
  ) {
    return { feed: 'uk', degraded: false, basis: 'timeout_recent_gb' }
  }
  return { feed: 'ww', degraded: true, basis: 'not_uk' }
}
