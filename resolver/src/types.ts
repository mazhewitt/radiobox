import type { LiveFeedBasis } from './liveFeedDecision.js'

export type ResolveKind = 'live_radio' | 'audio'

export interface Resolved {
  tier: 'tier1' | 'tier2' | 'tier3'
  title: string
  stream_url: string
  programme_id?: string | null
  /** BBC episode pid for on-demand items: the Tier 1 feed guid, or the Tier 3
   *  brand→episode step's child pid. Absent when the tier cannot know it. */
  episode_pid?: string | null
  vpid?: string | null
  expires_at?: string | null
  /** Internal, never serialised by a route: why live radio chose its feed.
   *  /play uses it to decide the WW fallback (bbc-live-stall-recovery/03). */
  live_feed_basis?: LiveFeedBasis
}

export type ResolveErrorKind =
  | 'unknown_entity'
  | 'tier_exhausted'
  | 'vpn_unavailable'
  | 'browser_unavailable'
  | 'upstream_bad'
  | 'validation'

export interface TriedTier {
  tier: 'tier1' | 'tier2' | 'tier3'
  reason: string
}

export class ResolverError extends Error {
  constructor(
    public readonly kind: ResolveErrorKind,
    public readonly status: number,
    message: string,
    public readonly tried?: TriedTier[],
    // Bounded, aggregatable cause code for the failing stage. `kind`/`status`
    // are the wire contract; `reason` is what an operator groups a Loki query
    // by. Optional: only stages that classify their failures set it.
    public readonly reason?: string,
  ) {
    super(message)
    this.name = 'ResolverError'
  }
}
