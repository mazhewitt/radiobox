import type { Candidate } from './vpidExtraction.js'

/**
 * The single stop-word list used everywhere a heard query is compared against
 * a programme title (canonical scorer + the catalog phonetic precompute).
 * Defined exactly once, here — the orchestrator consumes resolver-provided
 * scores and has no list of its own (unify-candidate-scoring).
 */
export const STOP_WORDS = new Set(['the', 'a', 'an', 'programme', 'show', 'podcast', 'radio', 'bbc', 'series'])

// ── The two emitted-score caps, documented together ──────────────────────────
//
// Both say the same kind of thing: "this score describes a WEAKNESS of the
// match, and must not be read as strength". They are stated here, once, as
// constants rather than left implicit in the scorer's arithmetic, so a future
// scoring tweak cannot silently reopen the loophole each one closes.
//
// Both are also 0.5, and that is not a coincidence: 0.5 is the largest value
// that is comfortably below every shipped HIGH_CONFIDENCE default (0.9) while
// staying comfortably above every shipped MIN_PLAUSIBLE default (0.4). A capped
// candidate must stay rankable — below MIN_PLAUSIBLE the orchestrator trims it
// out of the ranker prompt whenever a plausible sibling exists, so it could
// never be offered for confirmation, and "ask before playing" would quietly
// become "never play at all".
//
// **Neither cap can, on its own, survive an arbitrarily-low consumer
// threshold**, and it is worth saying that plainly rather than implying
// otherwise. No emitted number can: whatever value is chosen, a consumer whose
// HIGH_CONFIDENCE is configured below it reads the capped score as confident.
// SINGLE_TOKEN_CAP's own note records this honestly. The phonetic guarantee is
// therefore NOT left resting on this cap: the orchestrator additionally refuses
// to select a `phonetic: true` candidate on its deterministic-clear fast path at
// all, regardless of score or threshold (`ranking.rs`, `select`). That guard is
// what makes the invariant configuration-independent; the cap below is what
// states the invariant at the producer, keeps it true for every OTHER consumer
// of the score, and keeps a sound-alike from outranking a genuine token match in
// the merged ordering.

// A single surviving query token is weak evidence: cap it below the
// HIGH_CONFIDENCE auto-play/short-circuit band (default 0.9) against any
// multi-token title. The symmetric min-coverage already guarantees ≤ 0.5 for
// that shape; the explicit cap states the invariant so a future scoring tweak
// can't silently reopen the "fit" → "FIT ज़िंदगी" loophole. NOTE: the guard
// only holds while the HIGH_CONFIDENCE thresholds (resolver
// RADIOBOX_RESOLVER_HIGH_CONFIDENCE / orchestrator
// RADIOBOX_RANK_HIGH_CONFIDENCE) stay above 0.5 — overriding either below
// that puts single-shared-token matches back in the auto-play band.
export const SINGLE_TOKEN_CAP = 0.5

/**
 * A phonetic (Double Metaphone) hit is a match the user's words never actually
 * made: the title scored where it did by sounding similar, not by overlapping.
 * Its emitted `score` is therefore capped, so that the number on the wire cannot
 * assert more confidence than the match earned — design D6 of
 * `2026-07-07-catalog-from-podcast-directory` ("a sound-alike never auto-plays"),
 * stated by construction at the producer instead of by threshold agreement
 * between two independently configured services.
 *
 * Applied at the merge, where the emitted score is computed, so it also governs
 * merged ordering: a sound-alike cannot outrank a genuine token match whose
 * score sits between the cap and the sound-alike's raw score.
 *
 * See the note above for what this cap does and does NOT guarantee on its own.
 */
export const PHONETIC_SCORE_CAP = 0.5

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

/**
 * The legacy auto-play path's relevance floor: a candidate auto-plays only when
 * at least this share of the QUERY's normalised tokens appears in its title
 * (.scratch/search-improvements/17). One real word of a longer garbage name
 * ("nonexistent-brand-12345-xyzzy" → "Russell Brand on Trial") is not enough.
 *
 * Deliberately one-sided, unlike `scoreTitle`'s symmetric min-coverage: a long
 * title must not punish a short real query ("today" vs "Farming Today" is
 * coverage 1.0 here). Only the query's own words are judged. This floor does
 * not change the score carried on each candidate; the orchestrator's
 * thresholds keep reading that.
 */
export const MIN_QUERY_COVERAGE = 0.5

/** Share of the query's distinct normalised tokens found in the title (0 when either is empty). */
export function queryCoverage(query: string, title: string): number {
  const qTokens = new Set(normalizeTokens(query))
  const tTokens = new Set(normalizeTokens(title))
  if (qTokens.size === 0 || tTokens.size === 0) return 0
  let shared = 0
  for (const tok of qTokens) if (tTokens.has(tok)) shared++
  return shared / qTokens.size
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
