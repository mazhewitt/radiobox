import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { phoneticEncode, type Logger } from './directory.js'
import {
  buildProgrammesIndex,
  parseAzPage,
  type AzPage,
  type ProgrammesIndexEntry,
} from './programmesIndex.js'

/**
 * Network side of the BBC `/programmes` A–Z **player** index: the 27-letter,
 * ~523-request crawl that feeds the PURE builder in `programmesIndex.ts`, plus
 * the snapshot persistence and refresh schedule around it.
 *
 * NOT a second Tier 1 source. "Tier 1" in this system names a playback path,
 * not a lookup: a candidate carrying `source: "tier1"` is played by parsing its
 * RSS feed, and these entries have no feed. Nothing here writes to
 * `catalogCache`.
 *
 * `src/index.ts` instantiates this at startup: `warm()` (snapshot-only, no
 * network) then `setProgrammesIndex(refresher.entries())` then `start()`. The
 * merged-path leg that consults it lives in `mergedSearch.ts`
 * (`programmesIndexSearch`); it writes to its own module-level map, never to
 * `catalogCache`.
 *
 * Snapshot format — deliberately NOT the raw payload, unlike `directory.ts`.
 * The raw crawl is 500+ pages of multi-megabyte JSON that would have to be
 * re-parsed and re-filtered on every start; the built index is ~5,265 small
 * rows. So the snapshot is the BUILT index:
 *
 *   { "version": 1, "built_at": "<ISO>", "entries": [ <ProgrammesIndexEntry> ] }
 *
 * The cost of that choice is that a change to the build rules in
 * `buildProgrammesIndex` does not take effect until the next successful crawl
 * rather than the next restart; bump `version` if a rule change must invalidate
 * held snapshots.
 */

const DEFAULT_BASE_URL =
  process.env.RADIOBOX_PROGRAMMES_AZ_BASE_URL ?? 'https://www.bbc.co.uk/programmes'
const DEFAULT_TIMEOUT_MS = 10_000
/** Polite spacing between requests. Tests pass 0. */
const DEFAULT_DELAY_MS = 200
/**
 * Runaway backstop, NOT a fitted bound. The real terminator is
 * `offset + returned >= total` (plus the end-of-letter 404); this cap exists
 * only so that a malformed or missing `total` cannot spin the loop forever, so
 * it belongs far above any plausible letter rather than just above the largest
 * one anybody happened to sample.
 *
 * It was previously 40, derived from "largest observed letter is 874 rows → 30
 * pages" — but that was letter `c`. The first full 27-letter crawl (2026-07-28)
 * showed `s` and `t` both exceed 1,200 rows (>40 pages), so the cap was firing
 * on real data and SILENTLY TRUNCATING the two biggest letters: the index came
 * out at 5,059 entries instead of 5,265, and `Today`, `The World at One` and
 * `The News Quiz` — three of the five titles this index exists to recover —
 * were missing, all three sorting under S/T.
 */
const DEFAULT_MAX_PAGES = 200
const DEFAULT_LETTERS = 'abcdefghijklmnopqrstuvwxyz@'.split('')

const REFRESH_INTERVAL_MS = 60 * 60 * 1_000
const REFRESH_MAX_AGE_MS = 24 * 60 * 60 * 1_000

/**
 * First degraded retry delay, then doubled per consecutive failure up to the
 * `REFRESH_INTERVAL_MS` ceiling: 5m → 10m → 20m → 40m → 1h → 1h …
 *
 * This deliberately does NOT reuse `refresher.ts`'s `DEGRADED_RETRY_MS` of 60 s.
 * That constant is correct for what it governs: the podcast directory is ONE
 * request, retried fast because the resolver shares the gluetun netns and loses
 * the startup race with the tunnel on every stack restart, so a 60 s retry is
 * cheap and the recovery is worth it. THIS refresher governs a ~523-request,
 * multi-minute crawl. A flat 60 s retry here would mean that a sustained
 * failure mode — schema drift, or a BBC block, both of which complete the
 * requests and simply yield nothing usable — re-runs the entire crawl
 * back-to-back for ever, against the same shared egress IP the directory fetch
 * and the Tier 3 browser search use. So a failure here would degrade unrelated
 * capabilities. Exponential backoff bounds that: an indefinite outage costs one
 * crawl per hour, not one per minute.
 */
const DEGRADED_BACKOFF_BASE_MS = 5 * 60 * 1_000

const SNAPSHOT_VERSION = 1

export interface ProgrammesCrawlOptions {
  baseUrl?: string
  snapshotPath?: string
  /** Per-request timeout. */
  timeoutMs?: number
  /** Polite spacing between requests; 0 skips the sleep entirely. */
  delayMs?: number
  /** Per-letter page backstop. */
  maxPages?: number
  letters?: string[]
  /** Injectable fetch for tests; defaults to the global. */
  fetchImpl?: typeof fetch
}

export type ProgrammesIndexSource = 'network' | 'snapshot' | 'empty'

function defaultSnapshotPath(): string {
  return (
    process.env.RADIOBOX_PROGRAMMES_SNAPSHOT_PATH ??
    resolve(process.cwd(), 'programmes-index-snapshot.json')
  )
}

/**
 * The A–Z player-slice URL for one letter and page. `letter` is percent-encoded:
 * the 27th "letter" is `@`, and both the raw and the encoded form are served
 * (verified live 2026-07-28), so encoding is the safe uniform choice.
 */
export function azPageUrl(baseUrl: string, letter: string, page: number): string {
  return `${baseUrl}/a-z/by/${encodeURIComponent(letter)}/player.json?page=${page}`
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms))
}

async function fetchPage(
  url: string,
  timeoutMs: number,
  doFetch: typeof fetch,
): Promise<Response> {
  const ac = new AbortController()
  const timer = setTimeout(() => ac.abort(), timeoutMs)
  try {
    // Same locale headers as `fetchDirectory` — the BBC serves locale-varying
    // content and we want the GB edition of the A–Z.
    return await doFetch(url, {
      signal: ac.signal,
      redirect: 'follow',
      headers: {
        'accept-language': 'en-GB,en;q=0.9',
        'user-agent': 'radiobox-resolver/0.1',
      },
    })
  } finally {
    clearTimeout(timer)
  }
}

/**
 * Crawl every page of one A–Z letter.
 *
 * Termination, in priority order:
 *  - **HTTP 404 on page > 1** — the normal end of a letter. The endpoint does
 *    NOT serve an empty JSON page past the last one; it 404s with an HTML body
 *    (verified live 2026-07-28: `z?page=1` → 18 rows, `z?page=2` → 404 HTML).
 *    So this is not warned.
 *  - any other non-2xx (including a 404 on page 1) — warned, letter abandoned.
 *  - an unparseable body — warned, letter abandoned.
 *  - an empty `tleo_titles`.
 *  - `offset + returned >= total`.
 *  - the `maxPages` backstop — warned.
 *
 * `parseAzPage` coerces a missing or non-numeric `total` to `0`, and a bare
 * `offset + returned >= total` reads that as "done after page 1" — a malformed
 * page would silently truncate the letter rather than fail loudly. So a
 * `total <= 0` on a NON-empty page is treated as unknown-length, warned once
 * per letter, and pagination continues until a 404 or an empty page ends it.
 *
 * Partial results are always kept: a bad letter must never be fatal to the
 * whole 27-letter crawl. A fetch that throws (timeout, socket error) DOES
 * propagate — `crawlAllLetters` catches it per letter.
 */
export async function crawlLetter(
  letter: string,
  logger: Logger,
  options: ProgrammesCrawlOptions = {},
): Promise<AzPage[]> {
  const baseUrl = options.baseUrl ?? DEFAULT_BASE_URL
  const timeoutMs = options.timeoutMs ?? DEFAULT_TIMEOUT_MS
  const delayMs = options.delayMs ?? DEFAULT_DELAY_MS
  const maxPages = options.maxPages ?? DEFAULT_MAX_PAGES
  const doFetch = options.fetchImpl ?? fetch

  const pages: AzPage[] = []
  let warnedUnknownTotal = false

  for (let page = 1; page <= maxPages; page++) {
    if (page > 1 && delayMs > 0) await sleep(delayMs)

    const url = azPageUrl(baseUrl, letter, page)
    const res = await fetchPage(url, timeoutMs, doFetch)

    if (res.status === 404 && page > 1) return pages
    if (!res.ok) {
      logger.warn(`programmes A–Z: letter '${letter}' page ${page} returned HTTP ${res.status}`)
      return pages
    }

    const parsed = parseAzPage(await res.text())
    if (!parsed) {
      logger.warn(`programmes A–Z: letter '${letter}' page ${page} was unparseable; stopping letter`)
      return pages
    }

    pages.push(parsed)
    const returned = parsed.tleo_titles.length
    if (returned === 0) return pages

    if (parsed.total <= 0) {
      if (!warnedUnknownTotal) {
        warnedUnknownTotal = true
        logger.warn(
          `programmes A–Z: letter '${letter}' page ${page} reports total 0 with ${returned} rows; ` +
            'treating the length as unknown and continuing until the letter is exhausted',
        )
      }
      continue
    }

    if (parsed.offset + returned >= parsed.total) return pages
  }

  // Actionable by design: the cap firing means either a genuinely enormous
  // letter or a `total` the pagination could not use, and the two are only
  // distinguishable from the reported total against the rows actually
  // collected. Without them the previous message ("truncated at the N-page
  // cap") cost a full 3.5-minute re-crawl to diagnose.
  const collected = pages.reduce((n, p) => n + p.tleo_titles.length, 0)
  const total = pages.length > 0 ? pages[pages.length - 1].total : 0
  logger.warn(
    `programmes A–Z: letter '${letter}' truncated at the ${maxPages}-page cap ` +
      `after ${collected} of a reported ${total} rows`,
  )
  return pages
}

/**
 * Crawl all 27 letters SEQUENTIALLY. Sequential is deliberate: this is a 500+
 * request crawl against a third party, and it runs off the startup path where
 * its wall-clock cost does not matter. A letter that throws is warned and
 * skipped so the other 26 still contribute.
 */
export async function crawlAllLetters(
  logger: Logger,
  options: ProgrammesCrawlOptions = {},
): Promise<AzPage[]> {
  const letters = options.letters ?? DEFAULT_LETTERS
  const all: AzPage[] = []
  for (const letter of letters) {
    try {
      const pages = await crawlLetter(letter, logger, options)
      all.push(...pages)
    } catch (err) {
      logger.warn(
        `programmes A–Z: letter '${letter}' crawl failed (${err instanceof Error ? err.message : String(err)}); skipping`,
      )
    }
  }
  return all
}

interface SnapshotDoc {
  version?: unknown
  built_at?: unknown
  entries?: unknown
}

/** Serialise the BUILT index (see the module doc-comment for why, not the raw pages). */
export function serializeIndexSnapshot(index: ReadonlyMap<string, ProgrammesIndexEntry>): string {
  return JSON.stringify({
    version: SNAPSHOT_VERSION,
    built_at: new Date().toISOString(),
    entries: [...index.values()],
  })
}

function isNonEmptyString(v: unknown): v is string {
  return typeof v === 'string' && v.trim().length > 0
}

function isPhoneticPair(v: unknown): v is [string, string] {
  return Array.isArray(v) && v.length === 2 && v.every((s) => typeof s === 'string')
}

/**
 * Parse a snapshot back into a PID-keyed index. Returns `null` — never throws —
 * for unparseable JSON, a missing/non-array `entries`, or a version we do not
 * recognise; the caller then treats the snapshot as absent and starts empty.
 *
 * A row missing a PID/title, or carrying a `kind` outside `brand|series`, is
 * skipped and counted in a single warn (the shape `parseDirectory` uses). A row
 * with a malformed `title_phonetic` is REPAIRED rather than dropped —
 * `phoneticEncode` is a pure function of the title, so recomputing it costs
 * nothing and keeps a usable entry.
 */
export function parseIndexSnapshot(
  raw: string,
  logger: Logger,
): Map<string, ProgrammesIndexEntry> | null {
  let doc: SnapshotDoc
  try {
    doc = JSON.parse(raw) as SnapshotDoc
  } catch {
    return null
  }
  if (!doc || typeof doc !== 'object') return null
  if (doc.version !== SNAPSHOT_VERSION) return null
  if (!Array.isArray(doc.entries)) return null

  const index = new Map<string, ProgrammesIndexEntry>()
  let skipped = 0

  for (const item of doc.entries) {
    const e = item as Record<string, unknown> | null
    if (!e || typeof e !== 'object') {
      skipped++
      continue
    }
    if (!isNonEmptyString(e.programme_id) || !isNonEmptyString(e.title)) {
      skipped++
      continue
    }
    if (e.kind !== 'brand' && e.kind !== 'series') {
      skipped++
      continue
    }
    const title = e.title
    index.set(e.programme_id, {
      programme_id: e.programme_id,
      title,
      kind: e.kind,
      network_id: isNonEmptyString(e.network_id) ? e.network_id : '',
      first_broadcast_date: isNonEmptyString(e.first_broadcast_date) ? e.first_broadcast_date : '',
      title_phonetic: isPhoneticPair(e.title_phonetic) ? e.title_phonetic : phoneticEncode(title),
    })
  }

  if (skipped > 0) {
    logger.warn(
      `programmes index snapshot: skipped ${skipped} malformed entries (missing PID or title, or bad kind)`,
    )
  }
  return index
}

/**
 * Best-effort snapshot write: a failure logs a WARN and is otherwise swallowed.
 *
 * Deliberately an IN-PLACE overwrite, not write-temp-then-rename, for the same
 * reason as `writeSnapshot` in `directory.ts`: in the Quadlet deployment the
 * snapshot path is a single-FILE bind mount, and a bind mount is bound to the
 * inode — an atomic rename would swap the inode and silently detach the
 * container's view from the host file, so the host would keep serving a stale
 * snapshot for ever. A torn in-place write is the graceful failure: the next
 * start's `parseIndexSnapshot` returns `null` and the refresher starts empty
 * and re-crawls.
 */
export function writeIndexSnapshot(
  raw: string,
  logger: Logger,
  options: ProgrammesCrawlOptions = {},
): void {
  const path = options.snapshotPath ?? defaultSnapshotPath()
  try {
    writeFileSync(path, raw, 'utf8')
  } catch (err) {
    logger.warn(
      `programmes index snapshot write failed (${path}): ${err instanceof Error ? err.message : String(err)}`,
    )
  }
}

/**
 * Owns the in-memory programmes index and its refresh schedule.
 *
 * The split from `CatalogRefresher` is the whole point of this class: the
 * podcast directory is ONE request, so `CatalogRefresher.warm()` can fetch it
 * on the startup path. This index is a ~523-request crawl, so `warm()` here is
 * snapshot-ONLY and never touches the network; `start()` kicks the crawl off in
 * the background and logs when it completes. Everything else mirrors
 * `CatalogRefresher`: the 24 h max-age, the self-rearming ticker, the in-place
 * map replacement so a captured reference stays live, and the "0 usable entries
 * is a soft failure, don't clobber the snapshot" guard.
 *
 * The one other divergence is the degraded cadence, which is an exponential
 * backoff rather than `CatalogRefresher`'s flat 60 s — see
 * `DEGRADED_BACKOFF_BASE_MS` for why the crawl's request count changes the
 * answer.
 */
export class ProgrammesIndexRefresher {
  private readonly cache = new Map<string, ProgrammesIndexEntry>()
  private readonly logger: Logger
  private readonly options: ProgrammesCrawlOptions
  private lastFetchAt = 0
  private source: ProgrammesIndexSource = 'empty'
  /** The background kick from `start()` and a ticker call can overlap. */
  private running = false
  /**
   * Consecutive failed refreshes, driving the degraded backoff. Incremented on
   * a zero-entry soft failure and on a refresh that throws; NOT incremented
   * when a tick was a no-op or when `running` dropped a concurrent call —
   * neither of those attempted a crawl. Reset to 0 by a successful refresh.
   */
  private failures = 0

  constructor(logger: Logger = console, options: ProgrammesCrawlOptions = {}) {
    this.logger = logger
    this.options = options
  }

  entries(): ReadonlyMap<string, ProgrammesIndexEntry> {
    return this.cache
  }

  getSource(): ProgrammesIndexSource {
    return this.source
  }

  private replace(next: Map<string, ProgrammesIndexEntry>): void {
    this.cache.clear()
    for (const [k, v] of next) this.cache.set(k, v)
  }

  /**
   * Startup load. Snapshot ONLY — it must never crawl and never fetch, because
   * the 523-request crawl must not sit on the startup path. `lastFetchAt` stays
   * at 0 either way so the first tick is eligible immediately.
   */
  async warm(): Promise<void> {
    const path = this.options.snapshotPath ?? defaultSnapshotPath()
    let index: Map<string, ProgrammesIndexEntry> | null = null
    try {
      index = parseIndexSnapshot(readFileSync(path, 'utf8'), this.logger)
    } catch {
      index = null
    }

    if (index && index.size > 0) {
      this.replace(index)
      this.source = 'snapshot'
    } else {
      this.replace(new Map())
      this.source = 'empty'
      this.logger.warn(
        `programmes index: no usable snapshot at ${path}; starting empty until the background crawl completes`,
      )
    }
    this.lastFetchAt = 0
    this.logger.info(`programmes index loaded: ${this.cache.size} entries (source: ${this.source})`)
  }

  /**
   * The degraded delay for the next tick: 5m, doubling per consecutive failure,
   * capped at the normal hourly interval. See `DEGRADED_BACKOFF_BASE_MS`.
   */
  private degradedDelayMs(): number {
    return Math.min(DEGRADED_BACKOFF_BASE_MS * 2 ** this.failures, REFRESH_INTERVAL_MS)
  }

  /**
   * Kick the crawl off in the background — NOT awaited, so startup is not
   * blocked — then arm the self-rearming ticker.
   *
   * Note the ordering: `arm()` runs BEFORE that first crawl resolves, so it
   * reads a `source` that is still `'snapshot'`/`'empty'` and a `failures` of 0,
   * and therefore always schedules the first tick at the base degraded delay.
   * That is deliberate and relied upon, not an oversight. If the crawl succeeds
   * in the meantime, the first tick finds the copy fresh and is a no-op, and its
   * own `arm()` then reads the settled state and moves to the hourly cadence; if
   * the crawl is still running, the `running` guard drops the overlapping call.
   * Either way the cadence converges after one tick, and the alternative —
   * arming only once the crawl resolves — would leave a multi-minute window with
   * no ticker armed at all.
   */
  start(): void {
    this.refresh().catch((err) => {
      this.logger.warn(
        `programmes index background crawl error: ${err instanceof Error ? err.message : String(err)}`,
      )
    })

    const arm = () => {
      const healthy = this.source === 'network' && this.failures === 0
      const delay = healthy ? REFRESH_INTERVAL_MS : this.degradedDelayMs()
      setTimeout(() => {
        this.tick()
          .catch((err) => {
            this.logger.warn(
              `programmes index refresh tick error: ${err instanceof Error ? err.message : String(err)}`,
            )
          })
          .finally(arm)
      }, delay)
    }
    arm()
  }

  /** One refresh tick. No-op unless the held copy is older than 24 h. */
  private async tick(): Promise<void> {
    if (Date.now() - this.lastFetchAt < REFRESH_MAX_AGE_MS) return
    await this.refresh()
  }

  /**
   * Crawl → build → persist. Concurrent runs are dropped (the background kick
   * from `start()` can still be in flight when a tick fires).
   *
   * A crawl that yields ZERO usable entries is a soft failure — schema drift or
   * a tunnel that is down should never replace a good index with an empty one,
   * nor clobber the snapshot on disk. In that case the entries, the source and
   * `lastFetchAt` are all left untouched, so the degraded cadence keeps
   * retrying — but `failures` is incremented so that cadence backs off rather
   * than re-running a 523-request crawl back-to-back for ever.
   */
  private async refresh(): Promise<void> {
    if (this.running) return
    this.running = true
    try {
      const pages = await crawlAllLetters(this.logger, this.options)
      const index = buildProgrammesIndex(pages, this.logger)
      if (index.size === 0) {
        this.failures++
        this.logger.warn(
          `programmes index crawl yielded 0 usable entries; keeping ${this.cache.size} entries and the existing snapshot ` +
            `(consecutive failures: ${this.failures}, next retry in ${Math.round(this.degradedDelayMs() / 60_000)} min)`,
        )
        return
      }
      this.replace(index)
      writeIndexSnapshot(serializeIndexSnapshot(index), this.logger, this.options)
      this.source = 'network'
      this.lastFetchAt = Date.now()
      this.failures = 0
      this.logger.info(`programmes index background crawl complete: ${index.size} entries`)
    } catch (err) {
      this.failures++
      throw err
    } finally {
      this.running = false
    }
  }
}
