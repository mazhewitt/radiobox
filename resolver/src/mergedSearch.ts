import type { Page } from 'playwright'
import { Candidate, searchCandidates } from './resolver.js'
import { getBrandLabel, resolvePodcastId } from './catalog.js'
import { scoreTitle } from './resolveRoute.js'

const HIGH_CONFIDENCE = parseFloat(
  process.env.RADIOBOX_RESOLVER_HIGH_CONFIDENCE ?? '0.9',
)

const RSS_BASE_URL = (process.env.RADIOBOX_RSS_BASE_URL ?? 'https://podcasts.files.bbci.co.uk').replace(/\/$/, '')
const RSS_PROBE_TIMEOUT_MS = 5_000

const BRAND_HREF_RE = /^\/sounds\/brand\/([a-zA-Z0-9]+)$/

export interface MergedResult {
  candidates: Candidate[]
  rankPathPre: 'catalog_short_circuit' | 'merged'
  tier1Count: number
  tier3Count: number
  tier3BrandsProbed: number
  tier3BrandsPromoted: number
  shortCircuitedTier3: boolean
  chosenProgrammeId: string | null
}

const PID_RE = /^b[0-9a-z]{7}$/

/**
 * Tier 1 leg: catalog name → PID → labelled candidate.
 * Returns at most one candidate (the catalog is a 1:1 name→PID map).
 *
 * Accepts raw PIDs (regex /^b[0-9a-z]{7}$/) directly without catalog lookup,
 * so the catalog self-mapping entries are not needed.
 *
 * NOTE: this does not probe RSS at search time. The catalog is hand-curated and
 * Slice 1 verified all entries have RSS feeds. RSS fetch happens at play time;
 * any feed failure surfaces there.
 */
function tier1Search(name: string): Candidate[] {
  const pid = PID_RE.test(name) ? name : resolvePodcastId(name)
  if (!pid) return []
  const label = getBrandLabel(pid)
  if (!label) return []
  return [{
    programme_id: pid,
    title: label,
    href: `/sounds/brand/${pid}`,
    source: 'tier1',
  }]
}

async function tier3Search(page: Page, name: string): Promise<Candidate[]> {
  const cands = await searchCandidates(page, name)
  return cands.map(c => ({ ...c, source: 'tier3' as const }))
}

/**
 * Merge Tier 1 and Tier 3 candidate lists, deduping by `programme_id`.
 * Tier 1 candidates appear first and win on ties (per design Decision 2).
 */
function mergeAndDedupe(tier1: Candidate[], tier3: Candidate[]): Candidate[] {
  const merged: Candidate[] = [...tier1]
  const seen = new Set(tier1.map(c => c.programme_id))
  for (const c of tier3) {
    if (seen.has(c.programme_id)) continue
    merged.push(c)
    seen.add(c.programme_id)
  }
  return merged
}

/**
 * Probe RSS HEAD for Tier 3 /sounds/brand/<id> candidates not already in Tier 1.
 * Candidates whose feed returns HTTP 200 are promoted to source:'tier1' so the
 * play path uses the cheaper RSS route instead of MediaSelector + VPID extraction.
 * Probes that timeout, 404, or error leave the candidate as tier3.
 */
async function probeBrandRssFeeds(
  tier3: Candidate[],
  tier1Pids: Set<string>,
): Promise<{ promoted: Candidate[]; probed: number; promoted_count: number }> {
  const brandCandidates = tier3.filter(c => BRAND_HREF_RE.test(c.href) && !tier1Pids.has(c.programme_id))
  if (brandCandidates.length === 0) {
    return { promoted: tier3, probed: 0, promoted_count: 0 }
  }

  const promotedSet = new Set<string>()
  await Promise.all(
    brandCandidates.map(async (c) => {
      try {
        const ac = new AbortController()
        const timer = setTimeout(() => ac.abort(), RSS_PROBE_TIMEOUT_MS)
        const res = await fetch(`${RSS_BASE_URL}/${c.programme_id}.rss`, {
          method: 'HEAD',
          signal: ac.signal,
        })
        clearTimeout(timer)
        if (res.ok) promotedSet.add(c.programme_id)
      } catch {
        // timeout or network error — leave as tier3
      }
    }),
  )

  const promoted = tier3.map(c =>
    promotedSet.has(c.programme_id) ? { ...c, source: 'tier1' as const } : c,
  )
  return { promoted, probed: brandCandidates.length, promoted_count: promotedSet.size }
}

/**
 * Run Tier 1 (curated catalog) and Tier 3 (BBC Sounds ARIA search) concurrently
 * and return the merged candidate list.
 *
 * Short-circuit: if Tier 1 returns a single candidate whose normalised-title
 * score against `name` is at or above HIGH_CONFIDENCE, return that single
 * candidate immediately and let the in-flight Tier 3 search complete in the
 * background (no result awaited).
 *
 * Otherwise wait for both legs, run a parallel RSS probe on Tier 3 brand
 * candidates to promote any with public RSS feeds to tier1, then merge.
 */
export async function mergedAudioSearch(page: Page, name: string): Promise<MergedResult> {
  // Start both legs concurrently. Wrap tier3 in a swallowed catch so a Tier 3
  // failure on the short-circuit path doesn't surface as an unhandled rejection.
  const tier1 = tier1Search(name)
  const tier3Promise: Promise<Candidate[]> = tier3Search(page, name).catch(() => [])

  if (tier1.length === 1) {
    const score = scoreTitle(name, tier1[0].title)
    if (score >= HIGH_CONFIDENCE) {
      // Fire-and-forget: don't await Tier 3. Already attached a .catch above.
      return {
        candidates: tier1,
        rankPathPre: 'catalog_short_circuit',
        tier1Count: 1,
        tier3Count: 0,
        tier3BrandsProbed: 0,
        tier3BrandsPromoted: 0,
        shortCircuitedTier3: true,
        chosenProgrammeId: tier1[0].programme_id,
      }
    }
  }

  const tier3Raw = await tier3Promise
  const tier1Pids = new Set(tier1.map(c => c.programme_id))
  const { promoted: tier3, probed, promoted_count } = await probeBrandRssFeeds(tier3Raw, tier1Pids)
  const merged = mergeAndDedupe(tier1, tier3)
  return {
    candidates: merged,
    rankPathPre: 'merged',
    tier1Count: tier1.length,
    tier3Count: tier3Raw.length,
    tier3BrandsProbed: probed,
    tier3BrandsPromoted: promoted_count,
    shortCircuitedTier3: false,
    chosenProgrammeId: null,
  }
}
