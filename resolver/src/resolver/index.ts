import type { Page } from 'playwright'
import type { VpnReadiness } from '../vpn.js'
import type { LiveFeedDecision } from '../liveFeedDecision.js'

export interface ResolverBrowserStatus {
  state: string
  lastError?: string
}
import type { Candidate } from './vpidExtraction.js'
import type { MergedResult } from '../mergedSearch.js'
import type { Resolved, TriedTier } from '../types.js'
import { resolveLiveRadio, resolveAudioBySearch, resolveAudioByCandidate } from './cascade.js'
import { searchAudio as runSearchAudio } from './searchAudio.js'
import { runTiers, skip } from './tierSpans.js'

export type ContentQuery =
  | { kind: 'live_radio'; name: string; forceFeed?: 'ww' }
  | { kind: 'audio_search'; name: string }
  | { kind: 'audio_candidate'; candidate: Candidate; episodePid?: string }

export interface ResolverLog {
  info: (fields: object, msg: string) => void
  /** Required: a missing wiring must fail the typecheck, not silently log a
   *  failure (e.g. a Tier 3 search failure) at info. */
  warn: (fields: object, msg: string) => void
  error?: (fields: object, msg: string) => void
}

export interface ResolverDeps {
  getPage: () => Promise<Page>
  getBrowserStatus: () => ResolverBrowserStatus
  resolveStationId: (name: string) => string | null
  getVpnReadiness: () => Promise<VpnReadiness>
  /** Live-radio feed choice (timeout-aware; bbc-live-stall-recovery/03).
   *  Required: a missing wiring must fail the typecheck, not silently fall
   *  back to the strict rule. */
  getLiveFeedDecision: () => Promise<LiveFeedDecision>
  getCookieHeader: (url?: string) => Promise<string | undefined>
  log: ResolverLog
}

export interface Resolver {
  resolveContent(query: ContentQuery): Promise<Resolved>
  searchAudio(name: string): Promise<MergedResult>
}

export { MergedResult } from '../mergedSearch.js'

export function createResolver(deps: ResolverDeps): Resolver {
  return {
    async resolveContent(query: ContentQuery): Promise<Resolved> {
      const tried: TriedTier[] = []
      switch (query.kind) {
        case 'live_radio':
          return await resolveLiveRadio(deps, query.name, tried, query.forceFeed)
        case 'audio_search':
          return await resolveAudioBySearch(deps, query.name, tried)
        case 'audio_candidate':
          return await resolveAudioByCandidate(deps, query.candidate, tried, query.episodePid)
      }
    },
    async searchAudio(name: string): Promise<MergedResult> {
      const page = await deps.getPage()
      const tier1Attrs: Record<string, unknown> = { outcome: 'miss' }

      // Search only: tier1 runs the merged search, tier2 never runs, and tier3's
      // record is derived from the search result. A failed search aborts after
      // its own tier1 span, as it always has.
      const walk = await runTiers<MergedResult>([
        ['tier1', { attrs: tier1Attrs, run: async () => {
          const r = await runSearchAudio(page, name, deps.log)
          tier1Attrs.outcome = r.tier1Count > 0 ? 'win' : 'miss'
          return r
        } }],
        ['tier2', ({ failure }) => {
          if (failure) throw failure.error
          return skip('search_only')
        }],
        ['tier3', ({ result }) => {
          if (result!.shortCircuitedTier3) return skip('catalog_short_circuit')
          const failure = result!.tier3Failure
          if (failure === undefined) return { outcome: result!.tier3Count > 0 ? 'win' : 'miss' }
          // A failed browser search is recorded the way the cascade records a
          // failed tier: a failing run (span `ok: false`) with a miss_reason,
          // so it never reads as a plain miss. The walk keeps tier1's result.
          return { attrs: { outcome: 'miss', miss_reason: 'search_failed', error: failure }, run: async () => { throw new Error(failure) } }
        }],
      ])
      return walk.result!
    },
  }
}
