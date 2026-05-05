import type { Page, Response } from 'playwright'
import { pageLooksLikeBbcChallenge } from './bbcChallenge.js'

const NAVIGATION_RETRIES = 4
const NAVIGATION_RETRY_DELAY_MS = 1_000

// BBC's anti-scrape challenge usually clears within a few seconds of a fresh
// retry on the same Chromium instance — the first hit sets up cookies/JA3
// fingerprint state, the second or third look "warmer". We give it 4 attempts
// (the first navigation counts as attempt 0); in practice 2-3 is usually
// sufficient but cold-start VPN IPs in BBC's flagged pool can take longer.
const BBC_CHALLENGE_RETRIES = 4
const BBC_CHALLENGE_RETRY_DELAY_MS = 1_500

function isAbortedNavigation(error: unknown): boolean {
  return error instanceof Error && error.message.includes('net::ERR_ABORTED')
}

export async function gotoDomContentLoaded(page: Page, url: string): Promise<Response | null> {
  let response: Response | null = null

  // First, the existing aborted-navigation retry loop (network-layer flake).
  for (let attempt = 0; attempt <= NAVIGATION_RETRIES; attempt += 1) {
    try {
      response = await page.goto(url, { waitUntil: 'domcontentloaded' })
      break
    } catch (error) {
      if (!isAbortedNavigation(error) || attempt === NAVIGATION_RETRIES) {
        throw error
      }

      await page.goto('about:blank', { waitUntil: 'load' }).catch(() => {})
      await page.waitForTimeout(Math.min(NAVIGATION_RETRY_DELAY_MS * 2 ** attempt, 5_000))
    }
  }

  // Only BBC URLs warrant the challenge-page retry: the heuristic is
  // BBC-specific and we don't want to slow down or false-positive on other
  // hosts.
  if (response && /(^|\.)bbc\.co\.uk$/i.test(new URL(url).hostname)) {
    for (let attempt = 0; attempt < BBC_CHALLENGE_RETRIES; attempt += 1) {
      if (!(await pageLooksLikeBbcChallenge(page))) break

      await page.waitForTimeout(BBC_CHALLENGE_RETRY_DELAY_MS)
      // Re-navigate; subsequent hits typically succeed because Chromium has
      // now exchanged cookies and JS fingerprint state with BBC.
      response = await page.goto(url, { waitUntil: 'domcontentloaded' }).catch(() => response)
    }

    // If after all retries the page is still a challenge, throw so callers
    // get a clear signal rather than silently processing the challenge page
    // as if it were the expected content.
    if (await pageLooksLikeBbcChallenge(page)) {
      throw new Error(
        'BBC anti-scrape challenge persisted after retries — VPN IP may be in a flagged pool. ' +
        'The caller should retry the request after a short delay.'
      )
    }
  }

  return response
}
