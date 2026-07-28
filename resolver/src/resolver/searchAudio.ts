import type { Page } from 'playwright'
import { mergedAudioSearch, type MergedResult } from '../mergedSearch.js'
import type { ResolverLog } from './index.js'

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
  }, 'merged audio search')

  return result
}
