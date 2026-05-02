import { Page } from 'playwright'
import { handleLoginRedirect } from './auth.js'
import { gotoDomContentLoaded } from './navigation.js'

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

async function findFirstAudioResult(page: Page, searchQuery: string) {
  const searchUrl = BBC_SOUNDS_SEARCH + encodeURIComponent(searchQuery)
  await gotoDomContentLoaded(page, searchUrl)
  await handleLoginRedirect(page, searchUrl)

  const result = await page.evaluate(() => {
    const extract = (selector: string, pattern: RegExp) => {
      const anchor = document.querySelector<HTMLAnchorElement>(selector)
      if (!anchor) return null

      const href = anchor.getAttribute('href')
      if (!href) return null

      return {
        title: (anchor.textContent || '').trim(),
        href,
        id: href.match(pattern)?.[1] ?? '',
      }
    }

    return extract('a[href*="/sounds/play/"]', /\/sounds\/play\/([a-zA-Z0-9]+)/)
      ?? extract('a[href*="/sounds/series/"], a[href*="/sounds/brand/"]', /\/sounds\/(?:series|brand)\/([a-zA-Z0-9]+)/)
  })

  if (!result) {
    return null
  }

  return {
    title: result.title,
    href: result.href,
    absoluteUrl: new URL(result.href, 'https://www.bbc.co.uk').toString(),
    id: result.id,
  }
}

/**
 * Resolve an on-demand query to programme metadata via browser search.
 */
export async function resolveOnDemand(page: Page, query: string): Promise<OnDemandMetadata> {
  const result = await findFirstAudioResult(page, query)

  if (!result) {
    throw new ResolveNotFoundError(`No matching programme found for query: ${query}`)
  }

  if (!result.id) {
    throw new Error(`Could not extract ID from search result href: ${result.href}`)
  }

  // Navigate to the programme page to extract the real VPID
  // This is more reliable than guessing from the search result URL
  await page.goto('about:blank', { waitUntil: 'load' }).catch(() => {})
  await gotoDomContentLoaded(page, result.absoluteUrl)
  await handleLoginRedirect(page, result.absoluteUrl)
  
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
    throw new Error(`Could not extract VPID from programme page: ${result.absoluteUrl}`)
  }

  return {
    title: result.title,
    id: result.id,
    vpid,
    url: result.absoluteUrl
  }
}
