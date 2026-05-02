import { getContext } from './browser.js'

const BBC_SOUNDS_COOKIE_URL = 'https://www.bbc.co.uk'

export function isBbcRelatedUrl(value: string): boolean {
  try {
    const hostname = new URL(value).hostname.toLowerCase()
    return hostname === 'bbc.co.uk'
      || hostname.endsWith('.bbc.co.uk')
      || hostname === 'bbci.co.uk'
      || hostname.endsWith('.bbci.co.uk')
  } catch {
    return false
  }
}

/**
 * Extract the cookie jar from the current Playwright context and format
 * it as a single `Cookie:` header value for use with mpv's
 * `--http-header-fields=Cookie: <value>`.
 *
 * Centralised so both playback.ts and the legacy /resolve path share one source.
 */
export async function getCookieHeader(targetUrl?: string): Promise<string | undefined> {
  const context = await getContext()
  const urls = [BBC_SOUNDS_COOKIE_URL]
  if (targetUrl && isBbcRelatedUrl(targetUrl)) {
    urls.push(targetUrl)
  }

  const cookies = await context.cookies([...new Set(urls)])
  if (!cookies.length) {
    return undefined
  }

  const seen = new Set<string>()
  const pairs: string[] = []
  for (const entry of cookies) {
    const pair = `${entry.name}=${entry.value}`
    if (!seen.has(pair)) {
      seen.add(pair)
      pairs.push(pair)
    }
  }
  return pairs.join('; ')
}
