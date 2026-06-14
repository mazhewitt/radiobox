import type { Candidate } from './vpidExtraction.js'

const STOP_WORDS = new Set(['the', 'a', 'an', 'programme', 'show', 'podcast', 'radio', 'bbc', 'series'])

function normalizeForScore(s: string): string {
  return s
    .toLowerCase()
    .replace(/[^a-z0-9\s]/g, ' ')
    .split(/\s+/)
    .filter(t => t.length > 0 && !STOP_WORDS.has(t))
    .join(' ')
}

/**
 * Thin token-overlap scoring for the single-call wrapper path.
 * Returns a value in [0, 1]. The heavyweight scoring lives orchestrator-side.
 *
 * An exact normalised-title match is claimed outright (1.0). Otherwise the score
 * is the fraction of DISTINCT query tokens present in the title — the title
 * tokens are deduped so a title that repeats a query word (e.g. "Farming Today
 * … Farming Today This Week" for query "today", from the episode-aware titles
 * added in 72e20c3) cannot score above 1, nor out-rank a cleaner match. A
 * non-exact full-overlap (superset) title is capped just below 1.0 so the exact
 * match always wins.
 */
export function scoreTitle(query: string, title: string): number {
  const q = normalizeForScore(query)
  const t = normalizeForScore(title)
  const qTokens = new Set(q.split(/\s+/).filter(Boolean))
  if (qTokens.size === 0) return 0
  if (q === t) return 1
  const tTokens = new Set(t.split(/\s+/).filter(Boolean))
  const matched = [...qTokens].filter(tok => tTokens.has(tok)).length
  return Math.min(matched / qTokens.size, 0.99)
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
