import type { Page } from 'playwright'

/**
 * BBC's web frontend serves a generic "error 404 - oops, the page you're
 * looking for is no longer here" page in two situations that look identical
 * to clients but have very different meanings:
 *
 *   1. The URL really does not exist (legitimate 404).
 *   2. BBC's anti-scrape / anti-fraud layer rejected the request — most
 *      commonly because the visitor has no warm cookies/cache (cold
 *      Chromium) on a known-flagged exit IP (NordVPN UK pool). The first
 *      hit gets the challenge page; subsequent hits with the same browser
 *      session usually succeed.
 *
 * We can't tell them apart from response status (BBC serves the challenge
 * with 200), but we can detect the challenge text in the rendered DOM and
 * retry. Detection uses the accessibility snapshot (ariaSnapshot) so we
 * don't rely on brittle CSS selectors like `h1, main h1, main h2` that
 * miss headings rendered outside `<main>` by BBC's anti-scrape React tree.
 */

// Heading text BBC uses on the challenge page. Lowercased for case-insensitive
// substring match. The wording has been stable across the redesigns we've
// observed; if BBC changes it, add the new phrasing here rather than
// loosening the predicate.
const CHALLENGE_SIGNATURES: ReadonlyArray<string> = [
  'error 404 - oops',
  'the page you\'re looking for is no longer here',
  'page you\'re looking for is no longer here',
]

export function looksLikeBbcChallenge(text: string | null | undefined): boolean {
  if (!text) return false
  const haystack = text.toLowerCase()
  return CHALLENGE_SIGNATURES.some((needle) => haystack.includes(needle))
}

/**
 * Check whether an aria snapshot (YAML-like string from Playwright's
 * {@link Page#ariaSnapshot}) contains a known BBC anti-scrape challenge
 * heading. The snapshot is DOM-structure-agnostic — it works regardless of
 * whether the heading sits inside or outside `<main>`.
 */
export function ariaSnapshotContainsChallenge(snapshot: string | null | undefined): boolean {
  if (!snapshot) return false

  // Aria snapshots list headings as lines like:
  //   - heading "error 404 - oops, the page you're looking for is no longer here" [level=2]
  // Extract the quoted heading text from each such line and test it.
  const headingPattern = /^\s*- heading "([^"]+)"/gm

  for (const match of snapshot.matchAll(headingPattern)) {
    if (looksLikeBbcChallenge(match[1])) {
      return true
    }
  }

  return false
}

/**
 * Detect whether the current page is the BBC anti-scrape challenge page
 * by taking an accessibility snapshot and scanning headings. This is more
 * reliable than a CSS-selector-based probe because the snapshot captures
 * every heading in the accessibility tree, regardless of where it sits in
 * the DOM.
 */
export async function pageLooksLikeBbcChallenge(page: Page): Promise<boolean> {
  try {
    const snapshot = await page.locator('body').ariaSnapshot()
    return ariaSnapshotContainsChallenge(snapshot)
  } catch {
    // If the page is in a transient state that breaks evaluation, treat as
    // not-a-challenge; the caller's normal error path will surface real
    // browser problems.
    return false
  }
}
