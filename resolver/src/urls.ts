// Import-free home for the resolver's own URL shapes (live-shim loopback URL,
// its Fastify route and matcher) and shared BBC endpoints. Must not import
// anything from src/ — that is what keeps it free of import cycles.
// See .scratch/archive/architecture-debt-survey/08-resolver-duplication-and-seams.md (R1).

/** The resolver's listen port. Read from env on each call, as both prior call sites did. */
export function resolverPort(): number {
  return parseInt(process.env.PORT ?? '3000', 10)
}

export const BBC_SOUNDS_SEARCH = 'https://www.bbc.co.uk/sounds/search?q='

/** Fastify route pattern served by liveShimRoute.ts. */
export const LIVE_SHIM_ROUTE = '/live-shim/:stationId.m3u8'

// True for the local shim URL (rewound playback). Both the loopback-origin
// anchor and the path fragment must match.
export const SHIM_URL_RE = /^https?:\/\/(?:127\.0\.0\.1|\[::1\]|localhost)(?::\d+)?\/live-shim\//

/** Loopback shim URL for a station. `ww` sessions carry `?feed=ww`; UK sessions get no query. */
export function liveShimUrl(stationId: string, feed: 'uk' | 'ww' = 'uk'): string {
  const feedQuery = feed === 'ww' ? '?feed=ww' : ''
  return `http://127.0.0.1:${resolverPort()}/live-shim/${stationId}.m3u8${feedQuery}`
}
