import type { Candidate } from './vpidExtraction.js'

/**
 * The single stop-word list used everywhere a heard query is compared against
 * a programme title (canonical scorer + the catalog phonetic precompute).
 * Defined exactly once, here — the orchestrator consumes resolver-provided
 * scores and has no list of its own (unify-candidate-scoring).
 */
export const STOP_WORDS = new Set(['the', 'a', 'an', 'programme', 'show', 'podcast', 'radio', 'bbc', 'series'])

// A single surviving query token is weak evidence: cap it below the
// HIGH_CONFIDENCE auto-play/short-circuit band (default 0.9) against any
// multi-token title. The symmetric min-coverage already guarantees ≤ 0.5 for
// that shape; the explicit cap states the invariant so a future scoring tweak
// can't silently reopen the "fit" → "FIT ज़िंदगी" loophole. NOTE: the guard
// only holds while the HIGH_CONFIDENCE thresholds (resolver
// RADIOBOX_RESOLVER_HIGH_CONFIDENCE / orchestrator
// RADIOBOX_RANK_HIGH_CONFIDENCE) stay above 0.5 — overriding either below
// that puts single-shared-token matches back in the auto-play band.
const SINGLE_TOKEN_CAP = 0.5

/**
 * Normalised token list for scoring: tokens are maximal runs of Unicode
 * letters, combining marks, and digits, lowercased, stop words dropped.
 * \p{M} keeps combining marks (e.g. Devanagari matras in "ज़िंदगी") inside a
 * token, so non-Latin title tokens survive and count toward reverse coverage
 * — normalisation never reduces a mixed-script title to its Latin subset.
 */
export function normalizeTokens(s: string): string[] {
  return (s.toLowerCase().match(/[\p{L}\p{M}\p{N}]+/gu) ?? []).filter(t => !STOP_WORDS.has(t))
}

/**
 * The canonical candidate scorer — the ONLY deterministic title scorer in the
 * system. Used by the Tier 1 pass, the short-circuit gate, the merged-list
 * sort, the single-call debug path, and (via the `score` carried on each
 * candidate) the orchestrator's threshold decisions.
 *
 * Symmetric: min(coverage-of-query-tokens-by-title,
 * coverage-of-title-tokens-by-query) over deduped normalised token sets, so a
 * query that is a strict subset of a longer title ("today" ⊂ "Farming Today")
 * cannot score as an exact match, and a repeated title word cannot inflate
 * the score above a genuine exact match.
 */
export function scoreTitle(query: string, title: string): number {
  const qTokens = new Set(normalizeTokens(query))
  const tTokens = new Set(normalizeTokens(title))
  if (qTokens.size === 0 || tTokens.size === 0) return 0
  let shared = 0
  for (const tok of qTokens) if (tTokens.has(tok)) shared++
  const score = Math.min(shared / qTokens.size, shared / tTokens.size)
  if (qTokens.size === 1 && tTokens.size > 1) return Math.min(score, SINGLE_TOKEN_CAP)
  return score
}

export function pickBestCandidate(query: string, candidates: Candidate[]): Candidate | null {
  if (candidates.length === 0) return null
  let best: Candidate | null = null
  let bestScore = -1
  for (const c of candidates) {
    const s = scoreTitle(query, c.title)
    if (s > bestScore) {
      bestScore = s
      best = c
    }
  }
  return best
}
