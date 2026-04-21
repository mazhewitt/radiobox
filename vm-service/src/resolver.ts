import { Page } from 'playwright'
import { handleLoginRedirect } from './auth.js'

const BBC_SOUNDS_SEARCH = 'https://www.bbc.co.uk/sounds/search?q='

export interface OnDemandMetadata {
  title: string
  id: string // typically programme ID or PID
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
 * Resolve an on-demand query to programme metadata via browser search.
 */
export async function resolveOnDemand(page: Page, query: string): Promise<OnDemandMetadata> {
  const searchUrl = BBC_SOUNDS_SEARCH + encodeURIComponent(query)
  await page.goto(searchUrl, { waitUntil: 'domcontentloaded' })
  await handleLoginRedirect(page, searchUrl)

  // Wait for results list to appear
  await page.waitForSelector('[data-testid="search-result"], [role="list"], [role="listitem"]', { timeout: 15_000 }).catch(() => {})

  // Find the first actual result link within the search results region.
  // We strongly prefer /play/ links as they are direct episode pages with VPIDs.
  const resultsRegion = page.locator('[data-testid="search-results"], [role="list"], .gel-layout, main, body')
  
  let link = resultsRegion.locator('a[href*="/sounds/play/"]').first()
  if (await link.count() === 0) {
    link = resultsRegion.locator('a[href*="/sounds/series/"], a[href*="/sounds/brand/"]').first()
  }
  
  if (await link.count() === 0) {
    throw new ResolveNotFoundError(`No matching programme found for query: ${query}`)
  }

  const title = await link.innerText()
  const href = await link.getAttribute('href')

  if (!href) {
    throw new Error('Search result has no link href')
  }

  const absoluteUrl = new URL(href, 'https://www.bbc.co.uk').toString()
  const idMatch = href.match(/\/play\/([a-zA-Z0-9]+)/) || 
                  href.match(/\/series\/([a-zA-Z0-9]+)/) || 
                  href.match(/\/brand\/([a-zA-Z0-9]+)/)
  const id = idMatch ? idMatch[1] : ''

  if (!id) {
    throw new Error(`Could not extract ID from search result href: ${href}`)
  }

  // Navigate to the programme page to extract the real VPID
  // This is more reliable than guessing from the search result URL
  await page.goto(absoluteUrl, { waitUntil: 'domcontentloaded' })
  
  // The VPID is often in a JSON-LD block or inside a window.__INITIAL_DATA__ script
  const vpid = await page.evaluate(() => {
    // Strategy 1: Look for playable_item pattern in all scripts (most reliable for BBC Sounds)
    // Example: {"type":"playable_item","id":"b01b8xkp",...}
    const scripts = Array.from(document.querySelectorAll('script'))
    for (const script of scripts) {
      const content = script.textContent || ''
      // Match "type":"playable_item","id":"([a-zA-Z0-9]+)"
      const match = content.match(/"type"\s*:\s*"playable_item"\s*,\s*"id"\s*:\s*"([a-zA-Z0-9]+)"/)
      if (match) return match[1]
    }

    // Strategy 2: Look for explicit vpid field in script tags (unparsed)
    for (const script of scripts) {
      const content = script.textContent || ''
      const match = content.match(/"vpid"\s*:\s*"([a-zA-Z0-9]+)"/)
      if (match) return match[1]
    }
    
    // Strategy 3: Look for patterns in the whole page source
    const pageContent = document.documentElement.innerHTML
    const contentMatch = pageContent.match(/"vpid"\s*:\s*"([a-zA-Z0-9]+)"/) || 
                        pageContent.match(/"type"\s*:\s*"playable_item"\s*,\s*"id"\s*:\s*"([a-zA-Z0-9]+)"/)
    if (contentMatch) return contentMatch[1]

    // Strategy 4: Fallback to a media player element
    const player = document.querySelector('[data-vpid]')
    if (player) return player.getAttribute('data-vpid')

    return null
  })

  if (!vpid) {
    throw new Error(`Could not extract VPID from programme page: ${absoluteUrl}`)
  }

  return {
    title,
    id,
    vpid,
    url: absoluteUrl
  }
}
