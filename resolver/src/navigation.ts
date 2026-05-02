import type { Page, Response } from 'playwright'

const NAVIGATION_RETRIES = 4
const NAVIGATION_RETRY_DELAY_MS = 1_000

function isAbortedNavigation(error: unknown): boolean {
  return error instanceof Error && error.message.includes('net::ERR_ABORTED')
}

export async function gotoDomContentLoaded(page: Page, url: string): Promise<Response | null> {
  for (let attempt = 0; attempt <= NAVIGATION_RETRIES; attempt += 1) {
    try {
      return await page.goto(url, { waitUntil: 'domcontentloaded' })
    } catch (error) {
      if (!isAbortedNavigation(error) || attempt === NAVIGATION_RETRIES) {
        throw error
      }

      await page.goto('about:blank', { waitUntil: 'load' }).catch(() => {})
      await page.waitForTimeout(Math.min(NAVIGATION_RETRY_DELAY_MS * 2 ** attempt, 5_000))
    }
  }

  return null
}
