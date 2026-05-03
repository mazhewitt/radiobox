import type { Page, Response } from 'playwright'
import { pageLooksLikeBbcChallenge } from './bbcChallenge.js'

const NAVIGATION_RETRIES = 4
const NAVIGATION_RETRY_DELAY_MS = 1_000

// BBC's anti-scrape challenge usually clears within a few seconds of a fresh
// retry on the same Chromium instance — the second hit looks "warmer" because
// the first set up cookies/JA3 fingerprint state. Two retries is enough in
// practice; more just adds latency to legitimate 404s.
const BBC_CHALLENGE_RETRIES = 2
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
  }

  return response
}
