import type { Page } from 'playwright'
import { mergedAudioSearch, type MergedResult } from '../mergedSearch.js'
import { scoreTitle, queryCoverage, MIN_QUERY_COVERAGE } from './candidatePick.js'
import type { ResolverLog } from './index.js'

/**
 * A candidate's emitted score: every candidate `mergedAudioSearch` returns
 * already carries one; the `scoreTitle` fallback is defensive only, for a
 * candidate constructed without it.
 */
export function relevanceScore(query: string, candidate: { title: string; score?: number }): number {
  return candidate.score ?? scoreTitle(query, candidate.title)
}

/**
 * The relevance floor of the legacy auto-play path, the ONE predicate shared by
 * the gate in `resolveAudioBySearch` and the `relevance_gate` log line below,
 * so the log can never report `kept` for a request the floor refuses: the gate
 * picks among exactly the candidates counted as kept. A
 * candidate passes when its score is above zero (refuses phonetic-only,
 * no-overlap rows) AND at least `MIN_QUERY_COVERAGE` of the query's tokens
 * appear in its title.
 */
export function passesRelevanceFloor(query: string, candidate: { title: string; score?: number }): boolean {
  return relevanceScore(query, candidate) > 0 && queryCoverage(query, candidate.title) >= MIN_QUERY_COVERAGE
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
  const kept = result.candidates.filter(c => passesRelevanceFloor(name, c)).length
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

  // Spec content-resolution "Network/proxy failure triggers fallback": a Tier 3
  // failure counts as zero candidates, but its reason must reach the logs.
  if (result.tier3Failure !== undefined) {
    log.warn({ query: name, tier: 'tier3', reason: result.tier3Failure }, 'tier3 search failed; continuing with tier1 candidates')
  }

  return result
}
