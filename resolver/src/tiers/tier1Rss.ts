import { XMLParser } from 'fast-xml-parser'
import { Resolved, ResolverError } from '../types.js'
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

// One bounded retry for transient failures (network throw or 5xx). The play
// path parses the feed at play time, so a single VPN/CDN blip would otherwise
// fail the whole turn — the tier1 cascade deliberately has no tier fallback.
const TRANSIENT_RETRY_DELAY_MS = 200

async function fetchFeed(url: string, headers: Record<string, string>): Promise<Response> {
  const attempt = () => fetch(url, { headers })
  let response: Response
  try {
    response = await attempt()
  } catch {
    await new Promise((r) => setTimeout(r, TRANSIENT_RETRY_DELAY_MS))
    try {
      response = await attempt()
    } catch (error) {
      throw new ResolverError('upstream_bad', 502, `RSS fetch failed twice for ${url}: ${error instanceof Error ? error.message : String(error)}`)
    }
  }
  if (response.status >= 500) {
    await new Promise((r) => setTimeout(r, TRANSIENT_RETRY_DELAY_MS))
    try {
      response = await attempt()
    } catch (error) {
      throw new ResolverError('upstream_bad', 502, `RSS fetch failed twice for ${url}: ${error instanceof Error ? error.message : String(error)}`)
    }
  }
  return response
}

export async function resolvePodcast(programmeId: string, label: string): Promise<Resolved> {
  const url = rssUrl(programmeId)
  const turnId = currentTurnId()
  const fetchHeaders: Record<string, string> = {}
  if (turnId) fetchHeaders['X-Radiobox-Turn'] = turnId
  const response = await fetchFeed(url, fetchHeaders)

  if (response.status === 404) {
    throw new ResolverError('unknown_entity', 404, `No RSS feed found for programme ${programmeId}`)
  }
  if (!response.ok) {
    throw new ResolverError('upstream_bad', 502, `RSS feed returned HTTP ${response.status} for ${url}`)
  }

  const xml = await response.text()
  let parsed: any
  try {
    parsed = parser.parse(xml)
  } catch (error) {
    throw new ResolverError('upstream_bad', 502, `Failed to parse RSS XML: ${error instanceof Error ? error.message : String(error)}`)
  }

  const channel = parsed?.rss?.channel
  const items = toArray(channel?.item)
  // Graceful empty-feed contract: a 200 with no <item> elements throws a typed
  // ResolverError (upstream_bad), not an unhandled exception. The merge step's
  // RSS-probe caller treats any thrown ResolverError as a non-promotion signal.
  if (items.length === 0) {
    throw new ResolverError('upstream_bad', 502, `RSS feed for ${programmeId} had no items`)
  }

  const latest = items[0]
  const enclosureUrl = latest?.enclosure?.['@_url']
    ?? (typeof latest?.link === 'string' ? latest.link : undefined)

  if (!enclosureUrl || typeof enclosureUrl !== 'string') {
    throw new ResolverError('upstream_bad', 502, `RSS feed for ${programmeId} had no playable enclosure URL`)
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
