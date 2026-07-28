import { phoneticEncode, type Logger } from './directory.js'

/**
 * A supplementary catalogue index: BBC `/programmes` A–Z **player** slice
 * (`GET /programmes/a-z/by/<letter>/player.json?page=N`, 30 per page, 27
 * letters).
 *
 * NOT a second Tier 1 source, despite sitting beside `directory.ts`. "Tier 1"
 * names a playback path here — a candidate carrying `source: "tier1"` is played
 * by parsing its RSS feed — and these entries have no feed. A match becomes a
 * `source: "tier3"` candidate that plays via `brandEpisode.ts`, excluded from
 * `tier1_count` and from the deterministic-clear Tier 1 short-circuit.
 *
 * This module is PURE — it parses and builds, and performs no network I/O. The
 * crawler that feeds it lives elsewhere, so that the 523-request crawl can be
 * moved off the startup path without dragging parsing logic with it.
 *
 * It is deliberately kept SEPARATE from the podcast directory catalog in
 * `directory.ts`: membership of that catalog is itself the claim that an RSS
 * feed exists, and these entries have none (they play via the `/programmes`
 * JSON brand resolution instead). The two sets are complementary, not nested —
 * 100 of the 1,004 directory entries are absent from the player slice.
 */

/**
 * One indexed programme. Mirrors `CatalogEntry` in `directory.ts` field-for-field
 * where the meanings coincide, so the merged path can score both with the same
 * code. `title_phonetic` is precomputed with the same `phoneticEncode` the
 * directory uses, so the two indexes' phonetic assists are comparable.
 */
export interface ProgrammesIndexEntry {
  programme_id: string
  title: string
  kind: 'brand' | 'series'
  network_id: string
  first_broadcast_date: string
  title_phonetic: [string, string]
}

/**
 * One parsed A–Z page. The pagination fields are carried verbatim so the
 * crawler can loop `?page=N` until `offset + returned >= total` without
 * re-parsing.
 */
export interface AzPage {
  page: number
  limit: number
  total: number
  offset: number
  tleo_titles: unknown[]
}

function isNonEmptyString(v: unknown): v is string {
  return typeof v === 'string' && v.trim().length > 0
}

function optionalString(v: unknown): string {
  return isNonEmptyString(v) ? v : ''
}

/**
 * Parse one A–Z `player.json` page. Returns `null` — never throws — for
 * unparseable JSON, a missing `atoz`, or a `tleo_titles` that is not an array:
 * a single bad page in a 523-request crawl must be skipped, not fatal to the
 * whole build.
 */
export function parseAzPage(raw: string): AzPage | null {
  let doc: unknown
  try {
    doc = JSON.parse(raw)
  } catch {
    return null
  }
  const atoz = (doc as { atoz?: Record<string, unknown> } | null)?.atoz
  if (!atoz || typeof atoz !== 'object' || !Array.isArray(atoz.tleo_titles)) return null
  const num = (v: unknown): number => (typeof v === 'number' && Number.isFinite(v) ? v : 0)
  return {
    page: num(atoz.page),
    limit: num(atoz.limit),
    total: num(atoz.total),
    offset: num(atoz.offset),
    tleo_titles: atoz.tleo_titles,
  }
}

/**
 * Build the PID-keyed index from parsed A–Z pages, applying the four measured
 * build rules (measurement: full 523-request crawl, 2026-07-28):
 *
 *  1. **Key by PID.** 878 of 6,143 radio brand/series rows are the same PID
 *     under more than one letter. Un-deduped the index is 14% redundant and the
 *     scorer sees exact-title ties that carry no information. Do not "simplify"
 *     this into an array. The collapse is LAST-write-wins and deliberately does
 *     NOT consult `preferredOf`: that arbitrates same-title-DIFFERENT-PID
 *     collisions, which is a different problem — one PID is one programme, so
 *     there is nothing to choose between. Those 878 duplicates were never
 *     checked for payload divergence, so the behaviour is pinned by a test
 *     rather than left to chance.
 *  2. **Title comes from the nested `programme.title`**, which the source
 *     already supplies un-inverted. Only the OUTER `tleo_titles[].title` is the
 *     inverted A–Z display string (`"Pact, The"`); 1,713 radio rows differ
 *     between the two. Reading the outer one would require an un-inverter and
 *     its edge cases — that is why the outer title is never read here.
 *  3. **Keep only `ownership.service.type === 'radio'`.** The 285 unique
 *     null-ownership brands/series are TV bulletins, sport, trailers and
 *     foreign-language World Service output. The null is real in the source
 *     (`/programmes/<pid>.json` agrees), not a crawl artefact, so treating
 *     absent/null ownership as "keep" would pull all of that in.
 *  4. **Bare episodes are excluded** (`programme.type` must be `brand` or
 *     `series`). An episode competes with its own parent inside the
 *     high-confidence band, and a confident wrong match on the play path
 *     *plays* the wrong thing.
 *
 * An entry missing a PID or a title is skipped rather than failing the build;
 * the count is logged once per build, in the shape `parseDirectory` uses.
 */
export function buildProgrammesIndex(
  pages: AzPage[],
  logger: Logger,
): Map<string, ProgrammesIndexEntry> {
  const index = new Map<string, ProgrammesIndexEntry>()
  let skipped = 0

  for (const page of pages) {
    for (const item of page.tleo_titles) {
      const programme = (item as { programme?: Record<string, unknown> } | null)?.programme
      if (!programme || typeof programme !== 'object') continue

      // Rule 3 — radio only. `ownership` may be entirely absent, and
      // `ownership.service.type` may be literally null; both mean "drop".
      const service = (programme.ownership as { service?: Record<string, unknown> } | null)?.service
      if (!service || service.type !== 'radio') continue

      // Rule 4 — brands and series only, never a bare episode.
      const kind = programme.type
      if (kind !== 'brand' && kind !== 'series') continue

      // Malformed: counted and reported, but never fatal.
      if (!isNonEmptyString(programme.pid) || !isNonEmptyString(programme.title)) {
        skipped++
        continue
      }

      // Rule 2 — the NESTED title, never `item.title`.
      const title = programme.title.trim()
      // Rule 1 — keyed by PID, so a repeat under another letter collapses.
      index.set(programme.pid, {
        programme_id: programme.pid,
        title,
        kind,
        network_id: optionalString(service.id),
        first_broadcast_date: optionalString(programme.first_broadcast_date),
        title_phonetic: phoneticEncode(title),
      })
    }
  }

  if (skipped > 0) {
    logger.warn(`programmes index: skipped ${skipped} malformed entries (missing PID or title)`)
  }
  return index
}

function dateValue(iso: string): number | null {
  if (!iso) return null
  const t = Date.parse(iso)
  return Number.isNaN(t) ? null : t
}

/**
 * Title-collision tie-break (rule 4 of the sizing measurement: 52 titles map to
 * more than one PID inside the net-new set, which PID-dedup does not resolve).
 *
 * `brand` beats `series` (decided at triage: the brand is the thing a listener
 * names). Within a kind, the later `first_broadcast_date` wins, and an entry
 * with no parseable date loses to one that has a parseable date. Both dateless,
 * or equal dates, returns `a` — deliberately STABLE, so the caller's iteration
 * order alone decides and the built index is deterministic across runs.
 *
 * Cheap here at build time; expensive at play time, where a confident wrong
 * match actually plays the wrong programme.
 */
export function preferredOf(
  a: ProgrammesIndexEntry,
  b: ProgrammesIndexEntry,
): ProgrammesIndexEntry {
  if (a.kind !== b.kind) return a.kind === 'brand' ? a : b

  const da = dateValue(a.first_broadcast_date)
  const db = dateValue(b.first_broadcast_date)
  if (da === null && db === null) return a
  if (da === null) return b
  if (db === null) return a
  if (da === db) return a
  return da > db ? a : b
}
