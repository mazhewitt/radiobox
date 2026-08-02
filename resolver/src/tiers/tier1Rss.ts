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

export async function resolvePodcast(programmeId: string, label: string): Promise<Resolved> {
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

  const latest = items[0]
  const enclosureUrl = latest?.enclosure?.['@_url']
    ?? (typeof latest?.link === 'string' ? latest.link : undefined)

  if (!enclosureUrl || typeof enclosureUrl !== 'string') {
    throw tier1Error('no_enclosure', 'upstream_bad', 502, `RSS feed for ${programmeId} had no playable enclosure URL`)
  }

  const episodeTitle = typeof latest?.title === 'string' ? latest.title : label

  return {
    tier: 'tier1',
    title: `${label} — ${episodeTitle}`,
    stream_url: enclosureUrl,
    programme_id: programmeId,
    vpid: null,
    expires_at: null,
  }
}
