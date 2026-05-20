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

/**
 * Parse a Playwright ariaSnapshot() YAML string and return audio programme candidates.
 * Handles two snapshot shapes Playwright emits, depending on version:
 *   - inline:  `- link "Title" [href="/sounds/play|series|brand/ID"]`
 *   - block:   `- link "Title, Description":` followed by a child `- /url: /sounds/...` line
 *              (the link's quoted text now includes the description after a comma)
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
    // The block form's quoted text is "Title, Description, ..." — keep just the
    // title up to the first comma. The inline form has only the title in quotes,
    // so the split is a no-op there.
    const cleanTitle = title.split(',')[0].trim()
    candidates.push({ programme_id: id, title: cleanTitle, href: href.trim() })
  }

  // Inline form (older Playwright snapshots, plus the synthetic snippets used in
  // unit tests): `- link "Title" [href="/sounds/..."]`
  const inlineRe = /link\s+"([^"]+)"\s+\[href="([^"]+)"\]/g
  let m: RegExpExecArray | null
  while ((m = inlineRe.exec(snapshot)) !== null) {
    push(m[1], m[2])
  }

  // Block form (current Playwright snapshots): a `link "..."` line followed
  // somewhere below by an indented `- /url: /sounds/...` child. Allow optional
  // YAML single-quote wrapping of the whole `link "..."` token, and tolerate any
  // number of intermediate child lines (text/paragraph/progressbar/etc.) between
  // the link and its /url child.
  const blockRe = /(?:^|\n)\s*-\s*'?link\s+"([^"]+)"'?:\s*\n(?:[^\n]*\n)*?\s*-\s*\/url:\s*(\S+)/g
  while ((m = blockRe.exec(snapshot)) !== null) {
    push(m[1], m[2])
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
