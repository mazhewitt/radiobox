import { getContext } from './browser.js'

const BBC_SOUNDS_COOKIE_URL = 'https://www.bbc.co.uk'

// BBC's authenticated session uses cookies set across several subdomains —
// www.bbc.co.uk, account.bbc.com, session.bbc.co.uk, open.live.bbc.co.uk —
// and MediaSelector / iPlayer endpoints check for the auth cookies on
// session.bbc.co.uk and account.bbc.com that aren't auto-included when you
// only ask Playwright for www.bbc.co.uk cookies. We seed the cookie request
// with all of these so the resulting Cookie header carries the full
// authenticated session whenever we hand it off to mpv or to a server-side
// fetch().
const BBC_AUTH_COOKIE_URLS: ReadonlyArray<string> = [
  'https://www.bbc.co.uk',
  'https://account.bbc.com',
  'https://session.bbc.co.uk',
  'https://open.live.bbc.co.uk',
]

export function isBbcRelatedUrl(value: string): boolean {
  try {
    const hostname = new URL(value).hostname.toLowerCase()
    return hostname === 'bbc.co.uk'
      || hostname.endsWith('.bbc.co.uk')
      || hostname === 'bbci.co.uk'
      || hostname.endsWith('.bbci.co.uk')
      || hostname === 'bbc.com'
      || hostname.endsWith('.bbc.com')
  } catch {
    return false
  }
}

/**
 * Extract the cookie jar from the current Playwright context and format
 * it as a single `Cookie:` header value for use with mpv's
 * `--http-header-fields=Cookie: <value>` or for a direct fetch().
 *
 * The Cookie HTTP header is server-side de-domain'd — once a cookie is in
 * the header, the receiving server doesn't check which domain set it —
 * so passing every BBC-domain cookie we have is safe and makes endpoints
 * like MediaSelector that span subdomains see the full authenticated
 * session.
 *
 * Centralised so both playback.ts and the legacy /resolve path share one source.
 */
export async function getCookieHeader(targetUrl?: string): Promise<string | undefined> {
  const context = await getContext()
  const urls: string[] = [...BBC_AUTH_COOKIE_URLS]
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

// Re-exported so playRoute.ts and tests can probe the canonical default URL.
export { BBC_SOUNDS_COOKIE_URL }
