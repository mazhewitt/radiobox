import { Resolved, ResolverError } from '../types.js'

// Default live-radio manifest base. We use the UK Akamai HLS path:
//   - hls/uk/.../aks (Akamai) requires the bbc-netns egress to be
//     UK-eligible per BBC's X-Ip_is_uk_combined signal. The earlier
//     belief that a Bearer JWT was required was wrong: the original
//     segment 403s were caused by NordVPN commercial pool exits being
//     flagged by Akamai as non-UK IPs, not by missing auth. With a
//     dedicated IP on AS212238 (CDNEXT Manchester), X-Ip_is_uk_combined
//     returns "yes" and segments serve 200 with no Bearer header.
//   - hls/nonuk/.../cfs (Cloudfront WW) remains available via the
//     RADIOBOX_LIVE_HLS_BASE_URL env override for regression testing
//     against the international feed. The WW feed silently substitutes
//     rights-restricted UK content (Radio 1 chart, 5 Live cricket, etc.)
//     rather than returning an error — making it unsuitable as the default
//     for a UK-resident user.
//   - We prefer HLS over DASH for the deterministic fallback because
//     ffmpeg's DASH demuxer mis-targets some live-edge fragment indices
//     and 404s its way to a TLS error mid-stream; ffmpeg's HLS demuxer
//     handles BBC's live segment numbering cleanly.
// If the dedicated IP loses UK eligibility, Akamai will 403 segments and
// mpv will exit non-zero — a loud, observable failure rather than the
// silent international-catalog substitution of the WW feed.
const LIVE_HLS_BASE_URL = process.env.RADIOBOX_LIVE_HLS_BASE_URL
  ?? process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks'

const MEDIA_SELECTOR_BASE_URL =
  'https://open.live.bbc.co.uk/mediaselector/6/select/version/2.0/format/json/mediaset/apple-ipad-hls/vpid'

// Live-radio CVID format: urn:bbc:pips:pid:<station>. The whole CVID is one
// path segment in the MediaSelector URL — note the trailing colon, not a
// slash; BBC returns selectionunavailable if you separate the CVID parts.
const LIVE_MEDIA_SELECTOR_URL =
  'https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:'

interface MediaSelectorConnection {
  href?: string
  transferFormat?: string
  protocol?: string
  supplier?: string
  dpw?: number
}

interface MediaSelectorMedia {
  connection?: MediaSelectorConnection[]
}

interface MediaSelectorResponse {
  media?: MediaSelectorMedia[]
  error?: string
  errors?: Array<{ id?: string; message?: string }>
}

function firstPlayableHlsUrl(payload: MediaSelectorResponse): string | null {
  for (const media of payload.media ?? []) {
    for (const connection of media.connection ?? []) {
      if (connection.transferFormat === 'hls' && connection.href) {
        return connection.href
      }
    }
  }
  return null
}

/**
 * Pick the best live-stream connection from a MediaSelector response.
 *
 * BBC currently returns multiple supplier/protocol/format combinations all at
 * the same dpw (priority weight). We prefer https + Akamai UK + HLS:
 * with a UK-eligible dedicated IP, Akamai's UK feed carries all rights-
 * restricted content; Cloudfront WW silently substitutes during UK-only slots.
 */
export function pickLiveStreamUrl(payload: MediaSelectorResponse): string | null {
  const connections: MediaSelectorConnection[] = []
  for (const media of payload.media ?? []) {
    for (const c of media.connection ?? []) {
      if (c.href) connections.push(c)
    }
  }
  if (!connections.length) return null

  const score = (c: MediaSelectorConnection): number => {
    let s = 0
    // Prefer https (avoids redirect + matches what the browser uses).
    if (c.protocol === 'https') s += 100
    // Prefer Akamai UK — canonical supplier for UK-eligible IPs. Cloudfront
    // WW is a tied-second-choice for clients without UK IP eligibility.
    if (c.supplier?.includes('akamai')) s += 40
    else if (c.supplier?.includes('cloudfront')) s += 10
    // Prefer HLS because ffmpeg follows BBC's live segment timeline cleanly.
    if (c.transferFormat === 'hls') s += 5
    else if (c.transferFormat === 'dash') s += 4
    s += c.dpw ?? 0
    return s
  }

  connections.sort((a, b) => score(b) - score(a))
  return connections[0]?.href ?? null
}

export function deterministicLiveDashUrl(stationId: string): string {
  return `${LIVE_HLS_BASE_URL.replace(/\/$/, '')}/${stationId}.m3u8`
}

/**
 * Resolve a live-radio station to a playable stream URL.
 *
 * Strategy:
 *   1. Try BBC MediaSelector with the supplied cookies. When the bbc-netns
 *      egress is UK-eligible (X-Ip_is_uk_combined: yes), MediaSelector may
 *      return selectionunavailable because the resolver doesn't carry a
 *      BBC Sounds Bearer JWT. We fall back to the deterministic UK Akamai
 *      URL in that case — the IP eligibility alone suffices for segments.
 *   2. If MediaSelector returns a connection list, we pick the highest-scoring
 *      connection (preferring https + Akamai + HLS).
 */
export async function resolveLiveRadio(
  stationId: string,
  label: string,
  cookieHeader?: string,
): Promise<Resolved> {
  try {
    return await resolveLiveViaMediaSelector(stationId, label, cookieHeader)
  } catch (error) {
    if (error instanceof ResolverError && /selectionunavailable/i.test(error.message)) {
      return {
        tier: 'tier2',
        title: label,
        stream_url: deterministicLiveDashUrl(stationId),
        programme_id: null,
        vpid: null,
        expires_at: null,
      }
    }
    throw error
  }
}

export async function resolveLiveViaMediaSelector(
  stationId: string,
  label: string,
  cookieHeader?: string,
): Promise<Resolved> {
  const url = `${LIVE_MEDIA_SELECTOR_URL}${stationId}/format/json/cors/1`
  return resolveFromMediaSelector(url, label, stationId, cookieHeader, 'live')
}

export async function resolveOnDemand(
  vpid: string,
  label: string,
  cookieHeader?: string,
): Promise<Resolved> {
  const url = `${MEDIA_SELECTOR_BASE_URL}/${vpid}`
  return resolveFromMediaSelector(url, label, vpid, cookieHeader, 'on-demand')
}

async function resolveFromMediaSelector(
  url: string,
  label: string,
  id: string,
  cookieHeader: string | undefined,
  kind: 'live' | 'on-demand',
): Promise<Resolved> {
  const headers: Record<string, string> = {}
  if (cookieHeader) {
    headers.Cookie = cookieHeader
  }

  const response = await fetch(url, { headers })

  if (!response.ok && response.status !== 404) {
    throw new ResolverError('upstream_bad', 502, `MediaSelector returned HTTP ${response.status} for ${id}`)
  }

  let payload: MediaSelectorResponse | { result?: string }
  try {
    payload = (await response.json()) as MediaSelectorResponse
  } catch (error) {
    if (response.status === 404) {
      throw new ResolverError('unknown_entity', 404, `MediaSelector had no stream for ${id}`)
    }
    throw new ResolverError('upstream_bad', 502, `MediaSelector returned malformed JSON for ${id}: ${error instanceof Error ? error.message : String(error)}`)
  }

  // BBC returns 404 with body `{"result":"selectionunavailable"}` for live
  // radio when the client doesn't carry a Bearer JWT (typical for our
  // server-side resolver). Surface that as the dedicated error string so
  // resolveLiveRadio can fall back to the deterministic UK Akamai URL.
  // A 404 without that body (genuinely unknown station) still surfaces as
  // unknown_entity.
  const resultField = (payload as { result?: string }).result
  if (resultField === 'selectionunavailable'
      || (payload as MediaSelectorResponse).errors?.some((entry) => entry?.id === 'selectionunavailable')) {
    throw new ResolverError('upstream_bad', 502, `MediaSelector returned selectionunavailable for ${id}`)
  }

  if (response.status === 404) {
    throw new ResolverError('unknown_entity', 404, `MediaSelector had no stream for ${id}`)
  }

  const streamUrl = kind === 'live'
    ? pickLiveStreamUrl(payload as MediaSelectorResponse)
    : firstPlayableHlsUrl(payload as MediaSelectorResponse)
  if (!streamUrl) {
    throw new ResolverError('upstream_bad', 502, `MediaSelector returned no playable ${kind === 'live' ? 'live' : 'hls'} stream for ${id}`)
  }

  return {
    tier: kind === 'live' ? 'tier2' : 'tier3',
    title: label,
    stream_url: streamUrl,
    programme_id: null,
    vpid: id,
    expires_at: null,
  }
}
