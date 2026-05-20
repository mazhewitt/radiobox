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
 */
export function scoreTitle(query: string, title: string): number {
  const qTokens = new Set(normalizeForScore(query).split(/\s+/).filter(Boolean))
  const tTokens = normalizeForScore(title).split(/\s+/).filter(Boolean)
  if (qTokens.size === 0) return 0
  const matches = tTokens.filter(t => qTokens.has(t)).length
  return matches / qTokens.size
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
