import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { doubleMetaphone } from 'double-metaphone'

const DIRECTORY_URL = process.env.RADIOBOX_PODCAST_DIRECTORY_URL ?? 'https://www.bbc.co.uk/podcasts.json'
const FETCH_TIMEOUT_MS = 10_000

function defaultSnapshotPath(): string {
  return process.env.RADIOBOX_CATALOG_SNAPSHOT_PATH ?? resolve(process.cwd(), 'catalog-snapshot.json')
}

export type Logger = { warn: (msg: string) => void; info: (msg: string) => void }

/**
 * A single directory entry. Sourced straight from `podcasts.json`; the resolver
 * does NOT fetch per-entry RSS to build these — the play path parses the RSS at
 * play time. `title_phonetic` is the Double Metaphone encoding of the normalised
 * title, precomputed here so the merged path's phonetic assist is free per query.
 */
export interface CatalogEntry {
  programme_id: string
  title: string
  feed_url: string
  network_id: string
  last_publish_date: string
  title_phonetic: [string, string]
}

export type CatalogSource = 'network' | 'snapshot' | 'empty'

export interface LoadResult {
  catalog: Map<string, CatalogEntry>
  source: CatalogSource
}

export interface DirectoryOptions {
  url?: string
  snapshotPath?: string
  timeoutMs?: number
  /** Injectable fetch for tests; defaults to the global. */
  fetchImpl?: typeof fetch
}

interface RawDirectory {
  podcasts?: unknown
}

const STOP_WORDS = new Set(['the', 'a', 'an', 'programme', 'show', 'podcast', 'radio', 'bbc', 'series'])

/** Normalised token list shared with candidatePick's scoring convention. */
function normalizeTokens(s: string): string[] {
  return s
    .toLowerCase()
    .replace(/[^a-z0-9\s]/g, ' ')
    .split(/\s+/)
    .filter(t => t.length > 0 && !STOP_WORDS.has(t))
}

/**
 * Double Metaphone of a name, computed over the space-stripped normalised
 * token stream (so "More or Less" and "moreorless" encode identically). Returns
 * the `[primary, secondary]` pair the `double-metaphone` package produces.
 */
export function phoneticEncode(name: string): [string, string] {
  const joined = normalizeTokens(name).join('')
  if (!joined) return ['', '']
  return doubleMetaphone(joined)
}

function isNonEmptyString(v: unknown): v is string {
  return typeof v === 'string' && v.trim().length > 0
}

/**
 * Parse the raw directory JSON into a PID-keyed catalog map. Entries missing a
 * title, feed URL, or PID (`shortTitle`) are skipped; the skip count is logged.
 */
export function parseDirectory(raw: string, logger: Logger): Map<string, CatalogEntry> {
  const doc = JSON.parse(raw) as RawDirectory
  const list = Array.isArray(doc?.podcasts) ? doc.podcasts : []
  const catalog = new Map<string, CatalogEntry>()
  let skipped = 0

  for (const item of list) {
    const e = item as Record<string, unknown>
    if (!e || !isNonEmptyString(e.title) || !isNonEmptyString(e.feedUrl) || !isNonEmptyString(e.shortTitle)) {
      skipped++
      continue
    }
    const title = e.title.trim()
    catalog.set(e.shortTitle, {
      programme_id: e.shortTitle,
      title,
      feed_url: e.feedUrl,
      network_id: isNonEmptyString(e.networkId) ? e.networkId : '',
      last_publish_date: isNonEmptyString(e.lastPublishDate) ? e.lastPublishDate : '',
      title_phonetic: phoneticEncode(title),
    })
  }

  if (skipped > 0) {
    logger.warn(`catalog directory: skipped ${skipped} malformed entries (missing title, feed URL, or PID)`)
  }
  return catalog
}

/** Fetch the raw directory JSON, throwing on timeout or non-2xx. */
export async function fetchDirectory(options: DirectoryOptions = {}): Promise<string> {
  const url = options.url ?? DIRECTORY_URL
  const timeoutMs = options.timeoutMs ?? FETCH_TIMEOUT_MS
  const doFetch = options.fetchImpl ?? fetch
  const ac = new AbortController()
  const timer = setTimeout(() => ac.abort(), timeoutMs)
  try {
    // BBC serves locale-varying content; match the header convention used for
    // the userinfo probe in vpn.ts so the directory we get is the GB edition.
    const res = await doFetch(url, {
      signal: ac.signal,
      redirect: 'follow',
      headers: {
        'accept-language': 'en-GB,en;q=0.9',
        'user-agent': 'radiobox-resolver/0.1',
      },
    })
    if (!res.ok) throw new Error(`directory fetch returned HTTP ${res.status}`)
    return await res.text()
  } finally {
    clearTimeout(timer)
  }
}

/**
 * Best-effort snapshot write: a failure logs a WARN and is otherwise swallowed.
 *
 * Deliberately an IN-PLACE overwrite, not write-temp-then-rename: in the
 * Quadlet deployment the snapshot path is a single-FILE bind mount
 * (`/var/lib/radiobox/catalog-snapshot.json:/app/catalog-snapshot.json`), and
 * a bind mount is bound to the inode — an atomic rename would swap the inode
 * and silently detach the container's view from the host file. A torn
 * in-place write is graceful: the next startup's parse fails and the loader
 * falls through to `source: empty`.
 */
export function writeSnapshot(raw: string, logger: Logger, options: DirectoryOptions = {}): void {
  const path = options.snapshotPath ?? defaultSnapshotPath()
  try {
    writeFileSync(path, raw, 'utf8')
  } catch (err) {
    logger.warn(`catalog snapshot write failed (${path}): ${err instanceof Error ? err.message : String(err)}`)
  }
}

/**
 * Failure ladder for a fresh load: network → snapshot → empty.
 *   - network ok  → parse, persist snapshot, source 'network'
 *   - network bad → parse a prior snapshot if present, source 'snapshot'
 *   - neither     → WARN once, empty catalog, source 'empty' (never throws)
 */
export async function loadCatalog(logger: Logger, options: DirectoryOptions = {}): Promise<LoadResult> {
  try {
    const raw = await fetchDirectory(options)
    const catalog = parseDirectory(raw, logger)
    // A well-formed fetch that yields zero usable entries (top-level schema
    // drift, or every entry malformed) must NOT overwrite the last good
    // snapshot with garbage. Treat it as a soft failure and fall through to the
    // snapshot rung of the ladder.
    if (catalog.size === 0) {
      throw new Error('directory fetch yielded 0 usable entries (schema drift?)')
    }
    writeSnapshot(raw, logger, options)
    return { catalog, source: 'network' }
  } catch (netErr) {
    const path = options.snapshotPath ?? defaultSnapshotPath()
    logger.warn(
      `catalog directory fetch failed (${netErr instanceof Error ? netErr.message : String(netErr)}); falling back to snapshot`,
    )
    try {
      const raw = readFileSync(path, 'utf8')
      const catalog = parseDirectory(raw, logger)
      return { catalog, source: 'snapshot' }
    } catch {
      logger.warn('catalog directory: no network and no snapshot; starting with an empty catalog')
      return { catalog: new Map(), source: 'empty' }
    }
  }
}
