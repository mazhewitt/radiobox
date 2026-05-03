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
 * retry. This module is pure UTF text matching — fast, allocation-free,
 * and safe to call after every navigation.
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
 * Cheap DOM probe: read main/h1 text content. The challenge page renders
 * its message in the first heading, so this catches it without a full
 * snapshot.
 */
export async function pageLooksLikeBbcChallenge(page: Page): Promise<boolean> {
  try {
    const headingText = await page.evaluate(() => {
      const h = document.querySelector('h1, main h1, main h2')
      return h ? (h.textContent || '').trim() : ''
    })
    return looksLikeBbcChallenge(headingText)
  } catch {
    // If the page is in a transient state that breaks evaluation, treat as
    // not-a-challenge; the caller's normal error path will surface real
    // browser problems.
    return false
  }
}
