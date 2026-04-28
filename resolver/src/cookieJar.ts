import { getContext } from './browser.js'

/**
 * Extract the cookie jar from the current Playwright context and format
 * it as a single `Cookie:` header value for use with mpv's
 * `--http-header-fields=Cookie: <value>`.
 *
 * Centralised so both playback.ts and the legacy /resolve path share one source.
 */
export async function getCookieHeader(): Promise<string | undefined> {
  const context = await getContext()
  const cookies = await context.cookies('https://www.bbc.co.uk')
  if (!cookies.length) {
    return undefined
  }
  return cookies.map((entry) => `${entry.name}=${entry.value}`).join('; ')
}