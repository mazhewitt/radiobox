import { Page } from 'playwright'
import { handleLoginRedirect } from '../auth.js'
import { gotoDomContentLoaded } from '../navigation.js'

const BBC_SOUNDS_SEARCH = 'https://www.bbc.co.uk/sounds/search?q='

// Pattern that matches audio programme hrefs in BBC Sounds. Anchored at end with
// a non-alphanumeric/slash character (or end of string) so /sounds/play/live/<station>
// doesn't match — live-station hrefs are not on-demand candidates.
const AUDIO_HREF_RE = /\/sounds\/(?:play|series|brand)\/([a-zA-Z0-9]+)(?=$|[^a-zA-Z0-9/])/

export interface Candidate {
  programme_id: string
  title: string
  href: string
  source?: 'tier1' | 'tier3'
  /** Canonical scorer value against the heard query; set on every candidate
   *  the merged path returns. The orchestrator's threshold decisions consume
   *  this verbatim — no other component recomputes it. */
  score?: number
  /** True when this candidate was contributed by a phonetic (Double Metaphone)
   *  pass rather than by token overlap — i.e. the match was made by SOUND, not by
   *  words. Set on EVERY candidate the merged path returns, on both lookup legs;
   *  absent and `false` are different things over the wire, and a consumer that
   *  has to guess which one it received cannot enforce anything.
   *
   *  Optional on the interface only because this same interface types the INBOUND
   *  `/resolve/chosen` and `/play/chosen` bodies, where an older orchestrator
   *  legitimately omits it. Outbound, it is always set.
   *
   *  It exists so a sound-alike is distinguishable downstream. Scoring it below
   *  HIGH_CONFIDENCE already stops it short-circuiting the resolver; it does not
   *  stop it being played, which is the half of design D6 that went unenforced. */
  phonetic?: boolean
}

export interface OnDemandMetadata {
  title: string
  id: string // programme ID or PID
  vpid: string // explicit MediaSelector VPID
  url: string
}

export class ResolveNotFoundError extends Error {
  constructor(message: string) {
    super(message)
    this.name = 'ResolveNotFoundError'
  }
}

// A search-result card whose href is /sounds/play|series/ is an EPISODE: BBC labels
// it with the brand name, but the episode-distinguishing text (season + episode) is
// carried in the card's child `paragraph` nodes. The trailing date·duration paragraph
// ("08 Jun 2026 , 14 mins") is regex-detectable and excluded from the title. The
// duration token is anchored as a whole word (`mins?`) so a genuine title paragraph
// containing "minimum"/"minister" prefixed by a date-shaped string is not dropped.
const DATE_DURATION_RE = /\b\d{1,2}\s+\w{3}\s+\d{4}\b.*\bmins?\b/i

// One `- link "..."` line, in either snapshot form. Group 2 captures the optional
// YAML single-quote wrap of the whole token (present when the accessible name
// contains apostrophes or quotes); group 3 is the accessible name (tolerating
// escaped `\"` inside it); group 4 the optional inline `[href="..."]`. For the
// block form the YAML mapping colon sits OUTSIDE the wrap (`- 'link "Title"':`),
// so the closing quote is matched before the colon.
const LINK_LINE_RE =
  /^(\s*)-\s*('?)link\s+"((?:[^"\\]|\\.)*)"(?:\s+\[href="([^"]+)"\])?\s*'?\s*:?\s*$/

const indentOf = (line: string): number => line.length - line.trimStart().length
// Undo YAML single-quoted-scalar escaping that Playwright applies to a wrapped
// accessible name: doubled apostrophes (`''` → `'`) and backslash-escaped quotes
// (`\"` → `"`). Only applied when the line was single-quote wrapped.
const unescapeWrappedName = (name: string): string =>
  name.replace(/''/g, "'").replace(/\\"/g, '"')
const stripYamlQuotes = (s: string): string => {
  const t = s.trim()
  if (t.length >= 2 && t.startsWith('"') && t.endsWith('"')) return t.slice(1, -1)
  if (t.length >= 2 && t.startsWith("'") && t.endsWith("'")) return t.slice(1, -1).replace(/''/g, "'")
  return t
}

/**
 * Compose the candidate title for one parsed link.
 *
 * Brand cards (`/sounds/brand/…`) keep the brand-only title (the accessible name's
 * first comma segment) — unchanged from the original behaviour. Episode cards
 * (`/sounds/play|series/…`) become EPISODE-AWARE: brand + the episode-distinguishing
 * `paragraph` nodes, excluding the date·duration line and the trailing description.
 * Falls back to the brand-only title when no child paragraphs are present (inline
 * form / DOM drift).
 */
function composeTitle(accessibleName: string, href: string, paragraphs: string[]): string {
  const brand = accessibleName.split(',')[0].trim()
  const isEpisode = href.includes('/sounds/play/') || href.includes('/sounds/series/')
  if (!isEpisode || paragraphs.length === 0) return brand

  // Drop the date·duration line, then drop the last remaining paragraph as the
  // free-text description (BBC orders cards: [season?], episode, description,
  // date·duration). What's left is the episode-distinguishing text. If nothing
  // remains (a card with only a description), fall back to the brand-only title
  // rather than leaking the synopsis into the title.
  const titleParas = paragraphs.filter(p => !DATE_DURATION_RE.test(p))
  const kept = titleParas.slice(0, -1)
  return kept.length === 0 ? brand : [brand, ...kept].join(' — ')
}

/**
 * Parse a Playwright ariaSnapshot() YAML string and return audio programme candidates.
 * Handles two snapshot shapes Playwright emits, depending on version:
 *   - inline:  `- link "Title" [href="/sounds/play|series|brand/ID"]`
 *   - block:   `- link "Brand, Episode, Description, …":` followed by indented child
 *              nodes (`- /url: …`, `- text: Brand`, `- paragraph: …`). The accessible
 *              name collapses everything into one comma string; the structured child
 *              `paragraph` nodes are the reliable source of the episode title.
 * The block form may also be YAML-quoted with single quotes when the text contains
 * apostrophes (e.g. `- 'link "Title with ''s":'`). We handle both.
 *
 * Drops non-audio results and de-duplicates by programme ID — preserving the first
 * occurrence so brand entries (which BBC ranks above episodes) win over their episode
 * children for the same programme name.
 */
export function parseSearchCandidates(snapshot: string): Candidate[] {
  const candidates: Candidate[] = []
  const seen = new Set<string>()

  const push = (title: string, href: string) => {
    const idMatch = AUDIO_HREF_RE.exec(href)
    if (!idMatch) return
    const id = idMatch[1]
    if (seen.has(id)) return
    seen.add(id)
    candidates.push({ programme_id: id, title: title.trim(), href: href.trim() })
  }

  const lines = snapshot.split('\n')
  for (let i = 0; i < lines.length; i++) {
    const lm = LINK_LINE_RE.exec(lines[i])
    if (!lm) continue
    const [, indentStr, wrap, rawName, inlineHref] = lm
    const accessibleName = wrap ? unescapeWrappedName(rawName) : rawName

    // Inline form: everything is on this one line. No structured children, so the
    // brand-only first-comma-segment title is all we have.
    if (inlineHref) {
      push(composeTitle(accessibleName, inlineHref, []), inlineHref)
      continue
    }

    // Block form: gather this link's child nodes (lines indented deeper than the
    // link line) until the indentation returns to the link's level or shallower —
    // which is where the next sibling link (e.g. "More episodes of …") begins.
    const linkIndent = indentStr.length
    let href: string | undefined
    const paragraphs: string[] = []
    for (let j = i + 1; j < lines.length; j++) {
      if (lines[j].trim() === '') continue
      if (indentOf(lines[j]) <= linkIndent) break
      const child = lines[j].trim()
      let cm: RegExpExecArray | null
      if ((cm = /^-\s*\/url:\s*(\S+)/.exec(child))) {
        if (!href) href = cm[1]
      } else if ((cm = /^-\s*paragraph:\s*(.+)$/.exec(child))) {
        paragraphs.push(stripYamlQuotes(cm[1]))
      }
      // `- text:` (the brand) and other child node types are ignored — the brand
      // is derived from the accessible name for parity with the brand-card path.
    }

    if (href) push(composeTitle(accessibleName, href, paragraphs), href)
  }

  return candidates
}

/**
 * Navigate to the BBC Sounds search page, snapshot the results region, and
 * return the parsed candidate list. No scoring, no first-pick.
 */
export async function searchCandidates(page: Page, query: string): Promise<Candidate[]> {
  const searchUrl = BBC_SOUNDS_SEARCH + encodeURIComponent(query)
  await gotoDomContentLoaded(page, searchUrl)
  await handleLoginRedirect(page, searchUrl)

  const resultsLocator = page.locator('[data-testid="search-results"], [role="list"]')
  const resultsCount = await resultsLocator.count()
  let snapshot: string
  if (resultsCount > 0) {
    snapshot = await resultsLocator.first().ariaSnapshot()
  } else {
    const mainLocator = page.locator('main')
    snapshot = (await mainLocator.count()) > 0
      ? await mainLocator.first().ariaSnapshot()
      : await page.locator('body').ariaSnapshot()
  }

  return parseSearchCandidates(snapshot)
}

/**
 * Given a chosen candidate, navigate to its programme page and extract the VPID.
 * The search phase is NOT repeated here — the caller is responsible for choosing.
 */
export async function resolveOnDemand(page: Page, candidate: Candidate): Promise<OnDemandMetadata> {
  const absoluteUrl = new URL(candidate.href, 'https://www.bbc.co.uk').toString()

  await page.goto('about:blank', { waitUntil: 'load' }).catch(() => {})
  await gotoDomContentLoaded(page, absoluteUrl)
  await handleLoginRedirect(page, absoluteUrl)

  const vpid = await page.evaluate(() => {
    const scripts = Array.from(document.querySelectorAll('script'))
    // Strategy 1: playable_item pattern
    for (const script of scripts) {
      const content = script.textContent || ''
      const match = content.match(/"type"\s*:\s*"playable_item"\s*,\s*"id"\s*:\s*"([a-zA-Z0-9]+)"/)
      if (match) return match[1]
    }
    // Strategy 2: explicit vpid field
    for (const script of scripts) {
      const content = script.textContent || ''
      const match = content.match(/"vpid"\s*:\s*"([a-zA-Z0-9]+)"/)
      if (match) return match[1]
    }
    // Strategy 3: whole-page regex
    const pageContent = document.documentElement.innerHTML
    const contentMatch = pageContent.match(/"vpid"\s*:\s*"([a-zA-Z0-9]+)"/) ||
                        pageContent.match(/"type"\s*:\s*"playable_item"\s*,\s*"id"\s*:\s*"([a-zA-Z0-9]+)"/)
    if (contentMatch) return contentMatch[1]
    // Strategy 4: data-vpid attribute
    const player = document.querySelector('[data-vpid]')
    if (player) return player.getAttribute('data-vpid')
    return null
  })

  if (!vpid) {
    throw new Error(`Could not extract VPID from programme page: ${absoluteUrl}`)
  }

  return {
    title: candidate.title,
    id: candidate.programme_id,
    vpid,
    url: absoluteUrl,
  }
}
