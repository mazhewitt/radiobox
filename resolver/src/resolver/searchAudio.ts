import type { Page } from 'playwright'
import { mergedAudioSearch, type MergedResult } from '../mergedSearch.js'
import { scoreTitle } from './candidatePick.js'
import type { ResolverLog } from './index.js'

/**
 * The relevance floor shared by the log line below and the legacy auto-play
 * path in `resolveAudioBySearch`: a candidate is "kept" when it shares at
 * least one non-stop token with the query, i.e. its emitted score is strictly
 * above zero. Every candidate `mergedAudioSearch` returns already carries that
 * score (`mergeAndDedupe`'s `emittedScore`, and the short-circuit branch sets
 * it too); the `scoreTitle` fallback is defensive only, for a candidate
 * constructed without one.
 */
export function relevanceScore(query: string, candidate: { title: string; score?: number }): number {
  return candidate.score ?? scoreTitle(query, candidate.title)
}

/**
 * Run the merged Tier 1 + Tier 3 audio search and emit the structured `'merged
 * audio search'` log line.
 *
 * Span emission is intentionally NOT done here: this helper is shared between
 * the public `Resolver.searchAudio` (called by `/resolve/candidates`, which
 * wraps it with three tier spans per the content-resolution spec) and the
 * internal cascade `resolveAudioBySearch` (whose tier spans are emitted by
 * `resolveAudioByCandidate` on the chosen candidate). Emitting spans here
 * would double-count for the cascade path.
 */
export async function searchAudio(
  page: Page,
  name: string,
  log: ResolverLog,
): Promise<MergedResult> {
  const result = await mergedAudioSearch(page, name)

  // Observability for the relevance floor. Purely descriptive here: nothing is
  // removed from `result.candidates`. On the `/resolve/candidates` path this
  // line is shared with, NOTHING is dropped — the orchestrator's ranker owns
  // that decision — so there the field reports what the legacy auto-play path
  // WOULD have gated.
  const kept = result.candidates.filter(c => relevanceScore(name, c) > 0).length
  const dropped = result.candidates.length - kept

  log.info({
    rank_path_pre: result.rankPathPre,
    tier1_count: result.tier1Count,
    tier3_count: result.tier3Count,
    // Deliberately its own count, folded into neither of the two above:
    // `tier1_count` means "played via RSS" and these entries have no feed,
    // while `tier3_count` means "the browser search returned it".
    programmes_index_count: result.programmesIndexCount,
    tier3_brands_probed: result.tier3BrandsProbed,
    tier3_brands_promoted: result.tier3BrandsPromoted,
    merged_count: result.candidates.length,
    short_circuited_tier3: result.shortCircuitedTier3,
    chosen_programme_id: result.chosenProgrammeId,
    query: name,
    relevance_gate: `dropped:${dropped} kept:${kept}`,
  }, 'merged audio search')

  return result
}
