import type { Page } from 'playwright'
import { Candidate, searchCandidates } from './resolver/vpidExtraction.js'
import { scoreTitle } from './resolver/candidatePick.js'
import { phoneticEncode, type CatalogEntry } from './catalog/directory.js'

const HIGH_CONFIDENCE = parseFloat(
  process.env.RADIOBOX_RESOLVER_HIGH_CONFIDENCE ?? '0.9',
)

// Max Double Metaphone edit distance for a phonetic hit. 1 catches a single
// mis-encoded syllable (e.g. "moral less" → "More or Less": MRLS vs MRRLS)
// without pulling in unrelated titles.
const PHONETIC_MAX_DISTANCE = 1

// Minimum encoded length for a code to participate in phonetic matching. Very
// short codes are dangerously ambiguous — "pm", "pam", "pom" all encode to the
// 2-char "PM" (a real Radio 4 show), so a flat distance-1 rule over them would
// mint junk candidates. Requiring ≥4-char codes keeps multi-syllable brands
// ("More or Less" → MRLS) matchable while dropping the short-name noise.
const MIN_PHONETIC_CODE_LEN = 4

const RSS_BASE_URL = (process.env.RADIOBOX_RSS_BASE_URL ?? 'https://podcasts.files.bbci.co.uk').replace(/\/$/, '')
// Override exists so a test or a slow-link deployment can shorten the probe; an
// unset or unparseable value keeps the production default.
const RSS_PROBE_TIMEOUT_MS = (() => {
  const override = Number.parseInt(process.env.RADIOBOX_RSS_PROBE_TIMEOUT_MS ?? '', 10)
  return Number.isNaN(override) ? 5_000 : override
})()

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

const PID_RE = /^[bmp][0-9a-z]{7}$/

let catalogCache: ReadonlyMap<string, CatalogEntry> = new Map()

export function setCatalogCache(cache: ReadonlyMap<string, CatalogEntry>): void {
  catalogCache = cache
}

function toCandidate(entry: CatalogEntry): Candidate {
  return {
    programme_id: entry.programme_id,
    title: entry.title,
    href: `/sounds/brand/${entry.programme_id}`,
    source: 'tier1',
  }
}

/** Epoch ms for a directory last-publish date; 0 if absent/unparseable. */
function publishMs(entry: CatalogEntry): number {
  const t = Date.parse(entry.last_publish_date)
  return Number.isNaN(t) ? 0 : t
}

/**
 * Minimum Levenshtein distance across the two Double Metaphone code pairs.
 * Code pairs shorter than MIN_PHONETIC_CODE_LEN are ignored (too ambiguous);
 * if no pair qualifies, returns Infinity (never a hit).
 */
function phoneticDistance(a: [string, string], b: [string, string]): number {
  let min = Infinity
  for (const x of a) {
    for (const y of b) {
      if (x.length < MIN_PHONETIC_CODE_LEN || y.length < MIN_PHONETIC_CODE_LEN) continue
      min = Math.min(min, levenshtein(x, y))
    }
  }
  return min
}

function levenshtein(a: string, b: string): number {
  const m = a.length
  const n = b.length
  if (m === 0) return n
  if (n === 0) return m
  let prev = Array.from({ length: n + 1 }, (_, i) => i)
  let curr = new Array<number>(n + 1)
  for (let i = 1; i <= m; i++) {
    curr[0] = i
    for (let j = 1; j <= n; j++) {
      const cost = a[i - 1] === b[j - 1] ? 0 : 1
      curr[j] = Math.min(prev[j] + 1, curr[j - 1] + 1, prev[j - 1] + cost)
    }
    ;[prev, curr] = [curr, prev]
  }
  return prev[n]
}

/**
 * Scan the catalog for the highest-scoring token match against `name`, using
 * the canonical `scoreTitle` scorer with freshness (`publishMs`) as the tie
 * break. This is the SINGLE implementation of the token-overlap pass — both
 * `tier1Search` (below) and the exported `catalogMatch` probe call this, so
 * there is one scorer, not two (per `2026-07-12-unify-candidate-scoring`).
 *
 * Returns null when the catalog is empty.
 */
function bestTokenMatch(name: string): { entry: CatalogEntry; score: number } | null {
  let best: { entry: CatalogEntry; score: number } | null = null
  for (const entry of catalogCache.values()) {
    const score = scoreTitle(name, entry.title)
    if (
      best === null ||
      score > best.score ||
      (score === best.score && publishMs(entry) > publishMs(best.entry))
    ) {
      best = { entry, score }
    }
  }
  return best
}

/**
 * Tier 1 leg: match the heard name against the in-memory directory catalog.
 *
 * Token pass: score every entry title with the canonical (symmetric)
 * `scoreTitle`; a highest scorer at or above HIGH_CONFIDENCE is returned alone
 * (ties broken by most recent last-publish date). This is the only path that
 * can short-circuit Tier 3. Below that band the best token match (if any)
 * still joins the merged set so the ranker can weigh it against Tier 3.
 *
 * Phonetic pass (only when the token pass finds no HIGH_CONFIDENCE winner): the
 * nearest Double Metaphone match within PHONETIC_MAX_DISTANCE is contributed as
 * an extra candidate. It carries the entry's real title, which scores below
 * HIGH_CONFIDENCE by token overlap, so it feeds the merged ranker but never
 * short-circuits (per design D6).
 *
 * Raw PIDs (regex /^[bmp][0-9a-z]{7}$/) are accepted directly without a
 * catalog *title* lookup — but a catalog *membership* check still decides
 * the candidate's `source`: the catalog only lists programmes with a public
 * podcast RSS feed, so `source: 'tier1'` is a claim that a feed exists at
 * `<RSS_BASE_URL>/<pid>.rss`. For a PID that isn't in the catalog (a Sounds-
 * only brand/episode, e.g. the BBC News brand `p002vsmz`, or a b-prefixed
 * programme with no public feed such as `b006qskw` / PM) that claim is
 * false — the feed 404s, and `resolveTier1Rss` deliberately has no
 * fallback (see `tiers/tier1Rss.ts`), so a wrongly-tagged `tier1` candidate
 * fails the whole turn with `tier_exhausted` instead of falling back to the
 * tier3 browser brand page it should have used. So: in-catalog → `tier1`
 * (real feed); not-in-catalog → `tier3` (browser path), same brand href.
 */
function tier1Search(name: string): Candidate[] {
  if (PID_RE.test(name)) {
    const entry = catalogCache.get(name)
    if (entry) return [toCandidate(entry)]
    return [{
      programme_id: name,
      title: name,
      href: `/sounds/brand/${name}`,
      source: 'tier3',
    }]
  }

  // Token-overlap pass with freshness tie-break — shared with catalogMatch.
  const best = bestTokenMatch(name)

  if (best && best.score >= HIGH_CONFIDENCE) return [toCandidate(best.entry)]

  // Below the short-circuit band: contribute the best token match (if any) to
  // the merged set — e.g. "FIT ज़िंदगी" at 0.5 stays visible to the ranker
  // without ever auto-playing. Bounded noise: at most ONE token-best entry
  // (plus one phonetic assist) rides along per query, and the orchestrator's
  // MIN_PLAUSIBLE trim keeps a weak ride-along out of the LLM prompt whenever
  // plausible alternatives exist.
  const contributed: Candidate[] = []
  if (best && best.score > 0) contributed.push(toCandidate(best.entry))

  // Phonetic assist — contributes to the merged set, never short-circuits.
  const q = phoneticEncode(name)
  if (!q[0] && !q[1]) return contributed
  let phon: { entry: CatalogEntry; distance: number } | null = null
  for (const entry of catalogCache.values()) {
    const distance = phoneticDistance(q, entry.title_phonetic)
    if (distance > PHONETIC_MAX_DISTANCE) continue
    if (
      phon === null ||
      distance < phon.distance ||
      (distance === phon.distance && publishMs(entry) > publishMs(phon.entry))
    ) {
      phon = { entry, distance }
    }
  }

  if (phon && !contributed.some(c => c.programme_id === phon!.entry.programme_id)) {
    contributed.push(toCandidate(phon.entry))
  }
  return contributed
}

/**
 * Read-only, no-I/O probe over the already-loaded catalog cache: the highest
 * `scoreTitle` match (freshness tie-break, same as `tier1Search`'s token
 * pass — both share `bestTokenMatch`). Returns null when the catalog is empty
 * or the best score is 0 (no title scored above zero against the query).
 *
 * Does NOT apply HIGH_CONFIDENCE or any other threshold — the raw score is
 * always returned on a hit; the caller (e.g. the orchestrator's index probe)
 * owns the threshold decision.
 */
export function catalogMatch(query: string): { pid: string; title: string; score: number } | null {
  const best = bestTokenMatch(query)
  if (!best || best.score === 0) return null
  return { pid: best.entry.programme_id, title: best.entry.title, score: best.score }
}

async function tier3Search(page: Page, name: string): Promise<Candidate[]> {
  const cands = await searchCandidates(page, name)
  return cands.map(c => ({ ...c, source: 'tier3' as const }))
}

/**
 * Merge Tier 1 and Tier 3 candidate lists, deduping by `programme_id`, then
 * order by the canonical symmetric score against `query` (ties keep insertion
 * order, so Tier 1 still wins on ties per design Decision 2). Each candidate
 * carries its score out to the orchestrator, whose threshold decisions consume
 * it verbatim — the orchestrator never recomputes.
 *
 * This ordering matters beyond display: when the LLM ranker is unavailable,
 * the orchestrator's fallback_deterministic path plays the top-scoring
 * candidate with ties broken by this merge order — so a spurious Tier 1
 * substring match (e.g. "today" ⊂ "Farming Today") must not sit ahead of the
 * genuine Tier 3 match just because Tier 1 candidates were always spliced in
 * first.
 */
function mergeAndDedupe(tier1: Candidate[], tier3: Candidate[], query: string): Candidate[] {
  const merged: Candidate[] = [...tier1]
  const seen = new Set(tier1.map(c => c.programme_id))
  for (const c of tier3) {
    if (seen.has(c.programme_id)) continue
    merged.push(c)
    seen.add(c.programme_id)
  }
  return merged
    .map((c, i) => ({ c, i, score: scoreTitle(query, c.title) }))
    .sort((a, b) => b.score - a.score || a.i - b.i)
    .map(({ c, score }) => ({ ...c, score }))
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
 * Run Tier 1 (YAML-warmed catalog) and Tier 3 (BBC Sounds ARIA search) concurrently
 * and return the merged candidate list.
 *
 * Short-circuit: if Tier 1 returns a single candidate whose canonical
 * (symmetric, Unicode-aware) score against `name` is at or above
 * HIGH_CONFIDENCE, return that single candidate immediately and let the
 * in-flight Tier 3 search complete in the background (no result awaited).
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
    // Short-circuit gate: the canonical scorer is symmetric, so a one-token
    // query that is a strict subset of a catalog title ("today" ⊂ "Farming
    // Today") scores min-coverage 0.5 and stays in the merged set for the
    // ranker instead of hijacking the show. A raw PID reference is exact by
    // construction — this holds regardless of whether the single tier1[]
    // candidate carries `source: 'tier1'` (in-catalog, has an RSS feed) or
    // `source: 'tier3'` (not in the catalog — see `tier1Search` above):
    // "short-circuit" only means "skip the wider Tier 3 search, we already
    // know the exact target"; which cascade tier resolves it from there is
    // decided later, downstream, by `candidate.source` alone.
    const score = PID_RE.test(name) ? 1 : scoreTitle(name, tier1[0].title)
    if (score >= HIGH_CONFIDENCE) {
      // Fire-and-forget: don't await Tier 3. Already attached a .catch above.
      //
      // tier1Count/tier3Count must reflect the candidate's ACTUAL source, not
      // "it came out of the tier1[] array" — for a not-in-catalog PID,
      // tier1Search (above) puts a `source: 'tier3'` candidate in that array
      // precisely because it does NOT have a catalog-backed RSS feed. Per
      // `content-resolution`'s "catalog short-circuit observability"
      // requirement, this log-derived count is the input for future catalog
      // retire/reshape decisions, so a catalog miss must not be counted as a
      // tier1 win — `resolver/index.ts` also derives the `resolver.tier1`
      // span outcome (`win`/`miss`) from `tier1Count > 0` alone.
      const isCatalogHit = tier1[0].source === 'tier1'
      return {
        candidates: [{ ...tier1[0], score }],
        rankPathPre: 'catalog_short_circuit',
        tier1Count: isCatalogHit ? 1 : 0,
        tier3Count: isCatalogHit ? 0 : 1,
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
  const merged = mergeAndDedupe(tier1, tier3, name)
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
