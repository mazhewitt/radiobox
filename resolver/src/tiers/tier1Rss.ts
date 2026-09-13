import { XMLParser } from 'fast-xml-parser'
import { Resolved, ResolverError, type ResolveErrorKind } from '../types.js'
import { currentTurnId } from '../span.js'

const RSS_BASE_URL = process.env.RADIOBOX_RSS_BASE_URL ?? 'https://podcasts.files.bbci.co.uk'

const parser = new XMLParser({
  ignoreAttributes: false,
  attributeNamePrefix: '@_',
  parseTagValue: true,
  trimValues: true,
})

function toArray<T>(value: T | T[] | undefined): T[] {
  if (!value) return []
  return Array.isArray(value) ? value : [value]
}

function rssUrl(programmeId: string): string {
  return `${RSS_BASE_URL.replace(/\/$/, '')}/${programmeId}.rss`
}

/**
 * Bounded cause codes for a Tier 1 miss, so `resolver.tier1 outcome=miss` says
 * WHY. Deliberately no `timeout` value: this path sets no deadline of its own,
 * so a timeout is raised by the runtime as an ordinary transport error and
 * cannot be told apart from a refused connection here. What separates them is
 * the span's `dur_ms` plus which side of the headers it failed on —
 * `fetch_failed` (nothing arrived) vs `body_read_failed` (headers did). Add a
 * `timeout` code only alongside an explicit deadline that produces it.
 */
export type Tier1MissReason =
  | 'fetch_failed'       // both attempts threw (connection refused, DNS, abort)
  | 'not_found'          // HTTP 404 — the feed does not exist
  | 'http_error'         // any other non-2xx, after the 5xx retry
  | 'body_read_failed'   // headers arrived, the body did not
  | 'parse_failed'       // body arrived but is not parseable XML
  | 'empty_feed'         // parsed fine, zero <item> elements
  | 'no_enclosure'       // newest item carries no playable URL
  | 'unknown_episode'     // an episode_pid was asked for that this feed lacks

// One bounded retry for transient failures (network throw, 5xx, or a body
// read that fails after headers arrive). The retried attempt now covers the
// body read too, not just the initial fetch() call — a 200 response whose
// body stream errors is exactly as transient as a dropped connection. The
// play path parses the feed at play time, so a single VPN/CDN blip would
// otherwise fail the whole turn — the tier1 cascade deliberately has no tier
// fallback. Ceiling: two attempts total, never three.
const TRANSIENT_RETRY_DELAY_MS = 200

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

function tier1Error(reason: Tier1MissReason, kind: ResolveErrorKind, status: number, message: string): ResolverError {
  return new ResolverError(kind, status, message, undefined, reason)
}

async function fetchFeedText(url: string, headers: Record<string, string>, programmeId: string): Promise<string> {
  let last: ResolverError | undefined
  for (let attempt = 0; attempt < 2; attempt++) {
    if (attempt > 0) await new Promise((r) => setTimeout(r, TRANSIENT_RETRY_DELAY_MS))

    let response: Response
    try {
      response = await fetch(url, { headers })
    } catch (error) {
      last = tier1Error('fetch_failed', 'upstream_bad', 502, `RSS fetch failed for ${url}: ${errorMessage(error)}`)
      continue
    }

    // A 404 is a deterministic answer, not a blip — never retried.
    if (response.status === 404) {
      throw tier1Error('not_found', 'unknown_entity', 404, `No RSS feed found for programme ${programmeId}`)
    }
    if (response.status >= 500) {
      last = tier1Error('http_error', 'upstream_bad', 502, `RSS feed returned HTTP ${response.status} for ${url}`)
      continue
    }
    if (!response.ok) {
      throw tier1Error('http_error', 'upstream_bad', 502, `RSS feed returned HTTP ${response.status} for ${url}`)
    }

    try {
      return await response.text()
    } catch (error) {
      last = tier1Error('body_read_failed', 'upstream_bad', 502, `RSS body read failed for ${url}: ${errorMessage(error)}`)
      continue
    }
  }
  throw last!
}

/**
 * One parsed feed item. Shared by the play path (`resolvePodcast`) and the
 * episode listing, so both see the same fields off the same parse.
 */
export interface FeedItem {
  episode_pid: string | null
  title: string
  subtitle: string | null
  /** The item's description text, markup stripped, `null` when absent/empty. */
  description: string | null
  published_at: string | null
  duration_s: number | null
  enclosure_url: string | null
}

function textOf(value: any): string | undefined {
  if (typeof value === 'string') return value
  if (typeof value === 'number') return String(value)
  if (value && typeof value === 'object' && '#text' in value) return textOf(value['#text'])
  return undefined
}

// Lenient pid extraction: take the last `:` or `/` separated segment of the
// guid (or `<ppg:canonical>`) and accept it only if it looks like a BBC pid —
// alphanumeric, 6-12 characters. `urn:bbc:podcast:m001abcd` -> `m001abcd`.
function episodePidOf(item: any): string | null {
  for (const raw of [textOf(item?.guid), textOf(item?.['ppg:canonical'])]) {
    if (!raw) continue
    const segment = raw.trim().split(/[:/]/).filter(Boolean).pop()
    if (segment && /^[a-z0-9]{6,12}$/i.test(segment)) return segment
  }
  return null
}

// `itunes:duration` arrives as "1234", "20:34" or "1:02:03" (and as a number
// when the parser coerces the plain-seconds form).
function durationOf(item: any): number | null {
  const raw = textOf(item?.['itunes:duration'])
  if (!raw) return null
  const parts = raw.trim().split(':')
  if (parts.length > 3) return null
  let seconds = 0
  for (const part of parts) {
    if (!/^\d+$/.test(part)) return null
    seconds = seconds * 60 + Number(part)
  }
  return seconds
}

// The BBC podcast feeds carry the blurb in `<description>` as CDATA'd HTML;
// some feeds only carry `<itunes:summary>` or `<content:encoded>`. The parser
// leaves CDATA bytes untouched, so tags AND entities have to be undone here.
const NAMED_ENTITIES: Record<string, string> = {
  amp: '&',
  lt: '<',
  gt: '>',
  quot: '"',
  apos: "'",
  nbsp: ' ',
}

function decodeEntities(text: string): string {
  return text.replace(/&(#x?[0-9a-f]+|[a-z]+);/gi, (whole, body: string) => {
    if (body[0] === '#') {
      const code = body[1] === 'x' || body[1] === 'X' ? parseInt(body.slice(2), 16) : Number(body.slice(1))
      return Number.isFinite(code) && code > 0 ? String.fromCodePoint(code) : whole
    }
    const named = NAMED_ENTITIES[body.toLowerCase()]
    return named ?? whole
  })
}

function descriptionOf(item: any): string | null {
  const raw =
    textOf(item?.description) ?? textOf(item?.['itunes:summary']) ?? textOf(item?.['content:encoded'])
  if (raw === undefined) return null
  // Block ends and `<br>` become spaces so sentences do not run together;
  // inline tags are dropped without a space so "<b>stats</b>." keeps its full
  // stop attached. Only TAG-SHAPED runs are stripped (`<` followed by a tag
  // name, `/` or `!`): CDATA may carry a literal "18 < 24" in prose, which a
  // bare `<[^>]*>` would swallow up to the next `>`. Entities are then
  // decoded and whitespace collapsed.
  const stripped = decodeEntities(
    raw
      .replace(/<\s*(br|\/p|\/div|\/li|\/tr|\/h[1-6])\b[^>]*>/gi, ' ')
      .replace(/<[A-Za-z/!][^>]*>/g, ''),
  )
    .replace(/\s+/g, ' ')
    .trim()
  return stripped === '' ? null : stripped
}

function publishedAtOf(item: any): string | null {
  const raw = textOf(item?.pubDate)
  if (!raw) return null
  const parsed = new Date(raw)
  return Number.isNaN(parsed.getTime()) ? null : parsed.toISOString()
}

function toFeedItem(item: any): FeedItem {
  const enclosureUrl = item?.enclosure?.['@_url']
    ?? (typeof item?.link === 'string' ? item.link : undefined)

  return {
    episode_pid: episodePidOf(item),
    title: textOf(item?.title) ?? '',
    subtitle: textOf(item?.['itunes:subtitle']) ?? null,
    description: descriptionOf(item),
    published_at: publishedAtOf(item),
    duration_s: durationOf(item),
    enclosure_url: typeof enclosureUrl === 'string' ? enclosureUrl : null,
  }
}

/**
 * The programme-feed cache. Keyed by programme id, TTL 10 min. The feeds carry
 * `max-age=300` upstream; episodes appear weekly, so ten minutes of staleness
 * costs nothing, while the 60 s it used to be meant every turn after a
 * minute's silence re-parsed the feed cold — 2.2–2.8 s on the Pi, past the
 * orchestrator's listing budget (found 2026-09-13). It lives HERE rather than in the listing route so that the
 * route and the play path (`resolvePodcast`) share one fetch: a cold listing of
 * the 2.7 MB More or Less feed cost 1.37 s and the `POST /play/chosen` that
 * followed it re-parsed the same bytes (tier1 span 1162 ms).
 *
 * Only successful parses are cached; a thrown `ResolverError` is never stored,
 * so a blip does not pin a miss for a minute. Stale entries are evicted on
 * read. Concurrent cold callers share the in-flight promise.
 *
 * The cache holds FEED ITEMS only — memory flags are joined per request by the
 * listing route, so an episode that finished a second ago still shows
 * `heard: true` on a listing served from cache.
 */
const FEED_CACHE_TTL_MS = 10 * 60_000

interface FeedCacheEntry {
  fetchedAt: number
  items: FeedItem[]
}

const feedCache = new Map<string, FeedCacheEntry>()
const feedInFlight = new Map<string, Promise<FeedItem[]>>()
let feedCacheTtlMs = FEED_CACHE_TTL_MS
let feedCacheNow: () => number = () => Date.now()

/** Test seam: override the TTL and/or the clock used by the feed cache. */
export function configureFeedCache(options: { ttlMs?: number; now?: () => number }): void {
  if (options.ttlMs !== undefined) feedCacheTtlMs = options.ttlMs
  if (options.now !== undefined) feedCacheNow = options.now
}

/** Test seam: drop every cached and in-flight feed and restore the defaults. */
export function resetFeedCacheForTests(): void {
  feedCache.clear()
  feedInFlight.clear()
  feedCacheTtlMs = FEED_CACHE_TTL_MS
  feedCacheNow = () => Date.now()
}

async function fetchAndParseFeed(programmeId: string): Promise<FeedItem[]> {
  const url = rssUrl(programmeId)
  const turnId = currentTurnId()
  const fetchHeaders: Record<string, string> = {}
  if (turnId) fetchHeaders['X-Radiobox-Turn'] = turnId

  const xml = await fetchFeedText(url, fetchHeaders, programmeId)

  let parsed: any
  try {
    parsed = parser.parse(xml)
  } catch (error) {
    throw tier1Error('parse_failed', 'upstream_bad', 502, `Failed to parse RSS XML: ${errorMessage(error)}`)
  }

  const channel = parsed?.rss?.channel
  const items = toArray(channel?.item)
  // Graceful empty-feed contract: a 200 with no <item> elements throws a typed
  // ResolverError (upstream_bad), not an unhandled exception, so the cascade
  // maps it to tier_exhausted rather than a 500. (This comment used to credit
  // "the merge step's RSS-probe caller" — that probe, `probeBrandRssFeeds` in
  // mergedSearch.ts, issues its own HEAD request and never calls this
  // function, so the contract's only consumer is the cascade.)
  if (items.length === 0) {
    throw tier1Error('empty_feed', 'upstream_bad', 502, `RSS feed for ${programmeId} had no items`)
  }

  return items.map(toFeedItem)
}

/**
 * Fetch and parse a programme's RSS feed into `FeedItem`s, in the feed's own
 * (newest-first) order — deliberately NOT sorted here, so callers that want a
 * different order say so. Served from the 60 s cache when warm.
 */
export async function fetchProgrammeFeed(programmeId: string): Promise<{ programmeId: string; items: FeedItem[] }> {
  const cached = feedCache.get(programmeId)
  if (cached) {
    if (feedCacheNow() - cached.fetchedAt < feedCacheTtlMs) return { programmeId, items: cached.items }
    feedCache.delete(programmeId)
  }

  const pending = feedInFlight.get(programmeId)
  if (pending) return { programmeId, items: await pending }

  const attempt = fetchAndParseFeed(programmeId)
  feedInFlight.set(programmeId, attempt)
  try {
    const items = await attempt
    feedCache.set(programmeId, { fetchedAt: feedCacheNow(), items })
    return { programmeId, items }
  } finally {
    feedInFlight.delete(programmeId)
  }
}

export async function resolvePodcast(programmeId: string, label: string, episodePid?: string): Promise<Resolved> {
  const { items } = await fetchProgrammeFeed(programmeId)

  let selected: FeedItem | undefined = items[0]
  if (episodePid) {
    selected = items.find((item) => item.episode_pid === episodePid)
    if (!selected) {
      throw tier1Error('unknown_episode', 'unknown_entity', 404, `RSS feed for ${programmeId} has no episode ${episodePid}`)
    }
  }

  if (!selected.enclosure_url) {
    throw tier1Error('no_enclosure', 'upstream_bad', 502, `RSS feed for ${programmeId} had no playable enclosure URL`)
  }

  const episodeTitle = selected.title || label

  return {
    tier: 'tier1',
    title: `${label} — ${episodeTitle}`,
    stream_url: selected.enclosure_url,
    programme_id: programmeId,
    episode_pid: selected.episode_pid,
    vpid: null,
    expires_at: null,
  }
}
