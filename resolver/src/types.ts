export type ResolveKind = 'live_radio' | 'podcast' | 'on_demand'

export interface Resolved {
  tier: 'tier1' | 'tier2' | 'tier3'
  title: string
  stream_url: string
  programme_id?: string | null
  vpid?: string | null
  expires_at?: string | null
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
  ) {
    super(message)
    this.name = 'ResolverError'
  }
}
