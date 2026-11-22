import type { Page } from 'playwright'
import { Candidate, searchCandidates } from './resolver/vpidExtraction.js'
import { scoreTitle, PHONETIC_SCORE_CAP } from './resolver/candidatePick.js'
import { phoneticEncode, type CatalogEntry } from './catalog/directory.js'
import { preferredOf, type ProgrammesIndexEntry } from './catalog/programmesIndex.js'
import { BRAND_HREF_RE } from './soundsHref.js'
import { fetchWithTimeout } from './fetchUtil.js'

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

export interface MergedResult {
  candidates: Candidate[]
  rankPathPre: 'catalog_short_circuit' | 'merged'
  tier1Count: number
  tier3Count: number
  programmesIndexCount: number
  tier3BrandsProbed: number
  tier3BrandsPromoted: number
  shortCircuitedTier3: boolean
  chosenProgrammeId: string | null
  /**
   * Why the Tier 3 browser search failed, when it did. A failure still counts
   * as zero Tier 3 candidates (the search continues with Tier 1); this field
   * only carries the reason out to the log line and the `resolver.tier3` span.
   * Absent when Tier 3 succeeded or was not awaited (short-circuit).
   */
  tier3Failure?: string
}

const PID_RE = /^[bmp][0-9a-z]{7}$/

let catalogCache: ReadonlyMap<string, CatalogEntry> = new Map()

export function setCatalogCache(cache: ReadonlyMap<string, CatalogEntry>): void {
  catalogCache = cache
}

/**
 * Whether a programme id is in the podcast-directory catalog — i.e. whether
 * the claim "an RSS feed exists at `<RSS_BASE_URL>/<pid>.rss`" holds. The same
 * membership test `tier1Search` makes for a raw PID, exposed for the episode
 * listing route (which is Tier-1-only and 404s outside the catalog).
 */
export function hasCatalogEntry(programmeId: string): boolean {
  return catalogCache.has(programmeId)
}

/**
 * The supplementary `/programmes` A–Z player-slice index (see
 * `catalog/programmesIndex.ts`). Deliberately a SEPARATE module-level map, and
 * deliberately never merged into `catalogCache`: membership of the directory
 * catalog is itself the claim that an RSS feed exists, and these entries have
 * none. Keeping the two stores apart is what makes the `tier1_count` /
 * short-circuit exclusion true by construction rather than by a filter a later
 * change can quietly delete.
 */
let programmesIndex: ReadonlyMap<string, ProgrammesIndexEntry> = new Map()

export function setProgrammesIndex(index: ReadonlyMap<string, ProgrammesIndexEntry>): void {
  programmesIndex = index
}

/**
 * `phonetic` is an explicit parameter with a `false` default rather than
 * something the phonetic branch patches on afterwards: that makes "was this
 * matched by sound?" a property of the call site that produced the candidate,
 * which is the only place that knows the answer.
 */
function toCandidate(entry: CatalogEntry, phonetic = false): Candidate {
  return {
    programme_id: entry.programme_id,
    title: entry.title,
    href: `/sounds/brand/${entry.programme_id}`,
    source: 'tier1',
    phonetic,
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
  return bestTokenIn(catalogCache, name, compareCatalogEntries)
}

/** Freshness tie-break for directory entries. Negative when `a` should win. */
function compareCatalogEntries(a: CatalogEntry, b: CatalogEntry): number {
  return publishMs(a) > publishMs(b) ? -1 : 0
}

/** The fields both lookup corpora share and `searchCorpus` reads. */
interface CorpusEntry {
  programme_id: string
  title: string
  title_phonetic: [string, string]
}

interface CorpusSearchOptions<E extends CorpusEntry> {
  /** Tie-break between equal scores/distances. Negative when `a` should win. */
  compare: (a: E, b: E) => number
  toCandidate: (entry: E, phonetic: boolean) => Candidate
}

function bestTokenIn<E extends CorpusEntry>(
  entries: ReadonlyMap<string, E>,
  name: string,
  compare: (a: E, b: E) => number,
): { entry: E; score: number } | null {
  let best: { entry: E; score: number } | null = null
  for (const entry of entries.values()) {
    const score = scoreTitle(name, entry.title)
    if (
      best === null ||
      score > best.score ||
      (score === best.score && compare(entry, best.entry) < 0)
    ) {
      best = { entry, score }
    }
  }
  return best
}

/**
 * The one lookup algorithm both in-memory legs run: the best `scoreTitle`
 * token match (alone when at or above HIGH_CONFIDENCE), otherwise the best
 * token match if it scored above zero plus at most one phonetic assist within
 * PHONETIC_MAX_DISTANCE, deduped by `programme_id`. The corpus-specific parts
 * — tie-break order and candidate shape — come in through `opts`; whether a
 * HIGH_CONFIDENCE hit may short-circuit Tier 3 is the caller's business.
 */
function searchCorpus<E extends CorpusEntry>(
  entries: ReadonlyMap<string, E>,
  name: string,
  opts: CorpusSearchOptions<E>,
): Candidate[] {
  const best = bestTokenIn(entries, name, opts.compare)

  if (best && best.score >= HIGH_CONFIDENCE) return [opts.toCandidate(best.entry, false)]

  // Below the short-circuit band: contribute the best token match (if any) to
  // the merged set — e.g. "FIT ज़िंदगी" at 0.5 stays visible to the ranker
  // without ever auto-playing. Bounded noise: at most ONE token-best entry
  // (plus one phonetic assist) rides along per query, and the orchestrator's
  // MIN_PLAUSIBLE trim keeps a weak ride-along out of the LLM prompt whenever
  // plausible alternatives exist.
  const contributed: Candidate[] = []
  if (best && best.score > 0) contributed.push(opts.toCandidate(best.entry, false))

  // Phonetic assist — contributes to the merged set, never short-circuits.
  const q = phoneticEncode(name)
  if (!q[0] && !q[1]) return contributed
  let phon: { entry: E; distance: number } | null = null
  for (const entry of entries.values()) {
    const distance = phoneticDistance(q, entry.title_phonetic)
    if (distance > PHONETIC_MAX_DISTANCE) continue
    if (
      phon === null ||
      distance < phon.distance ||
      (distance === phon.distance && opts.compare(entry, phon.entry) < 0)
    ) {
      phon = { entry, distance }
    }
  }

  if (phon && !contributed.some(c => c.programme_id === phon!.entry.programme_id)) {
    contributed.push(opts.toCandidate(phon.entry, true))
  }
  return contributed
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
      // A raw PID is exact by construction — nothing about it was heard.
      phonetic: false,
    }]
  }

  // Token pass (freshness tie-break, shared with catalogMatch via
  // `bestTokenIn`) + phonetic assist; a HIGH_CONFIDENCE hit comes back alone.
  return searchCorpus(catalogCache, name, { compare: compareCatalogEntries, toCandidate })
}

/** Which in-memory corpus a `catalogMatch` hit came from. */
export type CatalogMatchSource = 'directory' | 'programmes_index'

export interface CatalogMatchResult {
  pid: string
  title: string
  score: number
  source: CatalogMatchSource
}

/**
 * Read-only, no-I/O probe over the two already-loaded in-memory corpora: the
 * podcast-directory catalog AND the supplementary programmes index
 * (search-improvements/11 unit 2). Each corpus is scored SEPARATELY with the
 * canonical `scoreTitle` and its own tie-break (directory: freshness via
 * `bestTokenMatch`; index: `compareIndexEntries`), then the higher score wins.
 * An equal score across corpora goes to the directory entry — the same
 * directory-first rule `mergeAndDedupe` applies (its entries are
 * RSS-playable). The two stores are never merged. `source` names the corpus
 * the winner came from. Returns null when nothing scored above zero.
 *
 * Does NOT apply HIGH_CONFIDENCE or any other threshold — the raw score is
 * always returned on a hit; the caller (the orchestrator's index probe) owns
 * the threshold decision.
 */
export function catalogMatch(query: string): CatalogMatchResult | null {
  const dir = bestTokenMatch(query)
  const idx = bestTokenIn(programmesIndex, query, compareIndexEntries)
  const dirScore = dir?.score ?? 0
  const idxScore = idx?.score ?? 0
  if (dir && dirScore > 0 && dirScore >= idxScore) {
    return { pid: dir.entry.programme_id, title: dir.entry.title, score: dirScore, source: 'directory' }
  }
  if (idx && idxScore > 0) {
    return { pid: idx.entry.programme_id, title: idx.entry.title, score: idxScore, source: 'programmes_index' }
  }
  return null
}

/**
 * Total order over two index entries competing for the SAME query — the
 * title-collision tie-break of task 4.3, strengthened.
 *
 * `preferredOf` decides kind (brand beats series) then recency, and is
 * deliberately STABLE: on a genuine tie (same kind, both dateless or equal
 * dates) it returns its first argument. Task 4.3 proposed leaning on that
 * stability and feeding it from an ordered structure. We do something stronger
 * and cheaper: detect the genuine tie — `preferredOf(a, b) === a` AND
 * `preferredOf(b, a) === b`, which only holds when neither is strictly
 * preferred — and break it on the lexicographically smaller `programme_id`.
 * The comparison is then a total order, so the winner cannot depend on the
 * order the crawl happened to fill the map in, and no pre-grouping or sort is
 * needed at all. (Iteration order is not something we control: the map is the
 * live, in-place-mutated cache owned by `ProgrammesIndexRefresher`, refilled
 * from crawl order on every refresh.)
 *
 * Negative when `a` should win.
 */
function compareIndexEntries(a: ProgrammesIndexEntry, b: ProgrammesIndexEntry): number {
  const strictlyTied = preferredOf(a, b) === a && preferredOf(b, a) === b
  if (strictlyTied) {
    if (a.programme_id === b.programme_id) return 0
    return a.programme_id < b.programme_id ? -1 : 1
  }
  return preferredOf(a, b) === a ? -1 : 1
}

function toIndexCandidate(entry: ProgrammesIndexEntry, phonetic = false): Candidate {
  return {
    programme_id: entry.programme_id,
    title: entry.title,
    // `/sounds/brand/<pid>` for BOTH kinds. `resolveBrandEpisodeVpid` works
    // from the PID against the /programmes API and never inspects the href, and
    // a `series` PID resolves through it identically (verified live
    // 2026-07-28). Emitting `/sounds/series/<pid>` would fail `BRAND_HREF_RE`
    // and send the candidate to the browser instead.
    href: `/sounds/brand/${entry.programme_id}`,
    // Never 'tier1': these entries have no RSS feed, and `source: 'tier1'` is
    // precisely the claim that one exists (see `tier1Search`'s doc-comment).
    source: 'tier3',
    // Flagged on this leg too. The flag means "matched by sound", not "matched by
    // sound in the directory": D6's harm — a sound-alike playing the wrong show —
    // is about how the match was made, not which index it came from. This corpus
    // is ~5x the directory's, so a directory-only flag would leave the LARGER
    // collision surface unprotected.
    phonetic,
  }
}

/**
 * Second lookup leg: match the heard name against the supplementary programmes
 * index. Mirrors `tier1Search`'s shape — one best token match plus at most one
 * phonetic assist, same PHONETIC_MAX_DISTANCE / MIN_PHONETIC_CODE_LEN rules —
 * but differs from it in two ways that matter:
 *
 *  1. It NEVER short-circuits, not even at score 1.0. That is not because the
 *     candidates carry `source: 'tier3'` — the short-circuit deliberately can
 *     fire on a tier3 candidate (the not-in-catalog raw PID). The reason is
 *     different: a raw PID is exact BY CONSTRUCTION, whereas an index hit is a
 *     fuzzy TITLE match against a catalogue whose entries resolve to a playable
 *     episode only ~95.7% of the time (measured — see the change proposal).
 *     Short-circuiting would skip the browser search that could have rescued the
 *     ~1-in-23 that does not resolve. So an index match always joins the merged
 *     set and Tier 3 is always awaited.
 *  2. Ties are resolved by `compareIndexEntries` (kind, then recency, then PID)
 *     rather than by publish freshness, and that order is total, so the result
 *     does not depend on the map's iteration order.
 *
 * Bounded contribution — at most one token match plus one phonetic assist — for
 * the same reason `tier1Search` bounds itself, with more force: this corpus is
 * ~5,265 entries, five times the directory's.
 */
function programmesIndexSearch(name: string): Candidate[] {
  // A raw PID is already handled end-to-end by `tier1Search`'s passthrough
  // (which short-circuits on it); a title scan over a PID string would only
  // mint noise.
  if (PID_RE.test(name) || programmesIndex.size === 0) return []

  // Same algorithm as `tier1Search`; a HIGH_CONFIDENCE winner comes back alone
  // (the phonetic assist would be pure noise) but, unlike there, the caller
  // never treats it as a short-circuit.
  return searchCorpus(programmesIndex, name, {
    compare: compareIndexEntries,
    toCandidate: toIndexCandidate,
  })
}

async function tier3Search(page: Page, name: string): Promise<Candidate[]> {
  const cands = await searchCandidates(page, name)
  // `phonetic: false` explicitly, not by omission: there is no phonetic pass on
  // the browser leg at all, so a Tier 3 candidate is a title match by
  // construction — and the flag must be present on every candidate, not absent.
  return cands.map(c => ({ ...c, source: 'tier3' as const, phonetic: false }))
}

/**
 * Merge Tier 1 and Tier 3 candidate lists, deduping by `programme_id`, then
 * order by the canonical symmetric score against `query` (ties keep insertion
 * order, so Tier 1 still wins on ties per design Decision 2). Each candidate
 * carries its score out to the orchestrator, whose threshold decisions consume
 * it verbatim — the orchestrator never recomputes.
 *
 * This ordering matters beyond display: when the LLM ranker is unavailable,
 * the orchestrator's fallback_no_opinion path plays the top-scoring
 * candidate with ties broken by this merge order — so a spurious Tier 1
 * substring match (e.g. "today" ⊂ "Farming Today") must not sit ahead of the
 * genuine Tier 3 match just because Tier 1 candidates were always spliced in
 * first.
 *
 * The programmes-index list is a THIRD argument rather than something spliced
 * into `tier1` at the call site, and its position between the two is chosen,
 * not incidental:
 *  - AFTER `tier1`, because an index entry and a directory entry for the same
 *    programme share a PID and the dedupe keeps whichever was inserted first —
 *    the directory version is RSS-playable and must win.
 *  - BEFORE `tier3`, because at an equal score a catalogue-quality title should
 *    outrank a browser-scraped one.
 * Splicing it into `tier1` instead would put these candidates into
 * `tier1.length`, which is both `tier1Count` and the short-circuit gate.
 */
function mergeAndDedupe(
  tier1: Candidate[],
  programmesIndexCands: Candidate[],
  tier3: Candidate[],
  query: string,
): Candidate[] {
  const merged: Candidate[] = [...tier1]
  const seen = new Set(tier1.map(c => c.programme_id))
  for (const c of [...programmesIndexCands, ...tier3]) {
    if (seen.has(c.programme_id)) continue
    merged.push(c)
    seen.add(c.programme_id)
  }
  return merged
    .map((c, i) => ({ c, i, score: emittedScore(query, c) }))
    .sort((a, b) => b.score - a.score || a.i - b.i)
    .map(({ c, score }) => ({ ...c, score }))
}

/**
 * The score a candidate goes out on the wire with: the canonical token score,
 * capped at `PHONETIC_SCORE_CAP` when the candidate was contributed by a
 * phonetic pass.
 *
 * A sound-alike's token score describes a match the user's words never made, so
 * emitting it unmodified lets a downstream threshold read confidence into it.
 * Capping here — where the emitted score is computed, before the sort — means
 * the cap governs merged ORDER as well as the number, so a sound-alike cannot
 * sit ahead of a genuine token match scoring between the cap and its raw score.
 *
 * Only ever lowers: a phonetic hit already below the cap keeps its weaker score.
 *
 * See `candidatePick.ts`'s note on the two caps for what this does and does not
 * guarantee on its own (short version: it states the invariant at the producer,
 * but the configuration-independent half of D6 is the orchestrator's refusal to
 * deterministic-clear a `phonetic: true` candidate at all).
 */
function emittedScore(query: string, c: Candidate): number {
  const raw = scoreTitle(query, c.title)
  return c.phonetic ? Math.min(raw, PHONETIC_SCORE_CAP) : raw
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
        const res = await fetchWithTimeout(`${RSS_BASE_URL}/${c.programme_id}.rss`, {
          method: 'HEAD',
          timeoutMs: RSS_PROBE_TIMEOUT_MS,
        })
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
 *
 * A third, synchronous leg consults the supplementary programmes index. It is
 * NOT a Tier 1 source: its candidates carry `source: 'tier3'`, are counted
 * separately in `programmesIndexCount`, and can never trigger the short-circuit
 * (which is why the gate below reads `tier1[]` and nothing else).
 */
export async function mergedAudioSearch(page: Page, name: string): Promise<MergedResult> {
  // Start both legs concurrently. Wrap tier3 in a swallowed catch so a Tier 3
  // failure on the short-circuit path doesn't surface as an unhandled rejection.
  const tier1 = tier1Search(name)
  let tier3Failure: string | undefined
  const tier3Promise: Promise<Candidate[]> = tier3Search(page, name).catch((error: unknown) => {
    tier3Failure = error instanceof Error ? error.message : String(error)
    return []
  })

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
    // `emittedScore`, not raw `scoreTitle`: the phonetic cap applies on every
    // route out of the merged path, including this one. Today `tier1[]` can only
    // hold a phonetic candidate when every catalog title scored 0 by tokens (so
    // the gate below cannot fire anyway), but making the gate read the same
    // capped number the wire carries means a future change to `tier1Search`'s
    // contribution rule cannot quietly re-open the short-circuit to a
    // sound-alike.
    const score = PID_RE.test(name) ? 1 : emittedScore(name, tier1[0])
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
        programmesIndexCount: 0,
        tier3BrandsProbed: 0,
        tier3BrandsPromoted: 0,
        shortCircuitedTier3: true,
        chosenProgrammeId: tier1[0].programme_id,
      }
    }
  }

  // Second lookup leg, consulted AFTER the directory catalog and kept in its
  // own array. It must never join `tier1[]`: that array's length is both
  // `tier1Count` and the short-circuit gate, and these candidates are excluded
  // from both (see `programmesIndexSearch`).
  //
  // Called HERE, below the short-circuit's early return, not beside
  // `tier1Search` above it. The leg is two linear scans over ~5,265 entries,
  // one of them Levenshtein-per-entry (measured 3-5 ms typical, 19.2 ms for a
  // query that matches nothing — the worst case precisely because no early-out
  // fires). A short-circuited query discards the result, so running it up there
  // would put that cost on the one path the short-circuit exists to make fast.
  const programmesIndexRaw = programmesIndexSearch(name)

  const tier3Raw = await tier3Promise
  const tier1Pids = new Set(tier1.map(c => c.programme_id))
  // Index candidates are deliberately NOT fed to the probe. It exists to
  // promote brands the BROWSER search found that turn out to have a public
  // feed — `tier3BrandsProbed`/`tier3BrandsPromoted` mean exactly that — while
  // index entries are feedless by premise, and the ~916 that do overlap
  // `podcasts.json` are already in `catalogCache`, so the directory leg finds
  // them first and the PID dedupe keeps its tier1 version. An HTTP HEAD per
  // query to rediscover that is waste.
  const { promoted: tier3, probed, promoted_count } = await probeBrandRssFeeds(tier3Raw, tier1Pids)
  // …but if the probe DID promote a browser candidate to tier1, that RSS path
  // must beat the index's feedless duplicate of the same PID, which merge order
  // alone would not achieve (the index list is inserted first).
  const rssPlayablePids = new Set(
    [...tier1, ...tier3].filter(c => c.source === 'tier1').map(c => c.programme_id),
  )
  const programmesIndexCands = programmesIndexRaw.filter(
    c => !rssPlayablePids.has(c.programme_id),
  )
  const merged = mergeAndDedupe(tier1, programmesIndexCands, tier3, name)
  return {
    candidates: merged,
    rankPathPre: 'merged',
    tier1Count: tier1.length,
    tier3Count: tier3Raw.length,
    // Counted like `tier3Count`: what the leg PRODUCED, before dedupe — so the
    // observability question "how often does this index have something to say?"
    // is answerable independently of whether the directory also had it.
    programmesIndexCount: programmesIndexRaw.length,
    tier3BrandsProbed: probed,
    tier3BrandsPromoted: promoted_count,
    shortCircuitedTier3: false,
    chosenProgrammeId: null,
    ...(tier3Failure !== undefined ? { tier3Failure } : {}),
  }
}

/**
 * Test-only handle on the two private lookup legs, for the characterisation
 * test that pins their ordered candidate lists (tests/unit/mergedSearchCharacterisation.test.ts).
 */
export const __searchLegsForTest = { tier1Search, programmesIndexSearch }
