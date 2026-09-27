import { Resolved, ResolverError } from '../types.js'
import { currentTurnId } from '../span.js'
import { errorMessage } from '../fetchUtil.js'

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
// Neither env var is set by deploy/ today (Pi or Fusion VM), so the defaults
// below are what prod runs; the shim/swap base (liveShim.ts) derives from
// this same constant via deterministicLiveDashUrl, so they cannot disagree.
const LIVE_HLS_BASE_URL = process.env.RADIOBOX_LIVE_HLS_BASE_URL
  ?? process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks'

// The international (WW) counterpart of the base above, used by degraded mode
// when the VPN exit is not UK-eligible. Measured 2026-08-06 from a Swiss IP:
// this Cloudfront path serves segments 200 for bbc_radio_fourfm,
// bbc_world_service, bbc_radio_two and bbc_6music while the UK Akamai path 403s
// on all four. See .scratch/bbc-vpn-uk-exit-blocked/03.
//
// The caveat in the LIVE_HLS_BASE_URL comment above still stands and is the
// whole reason this is a *fallback* rather than the default: the WW feed
// silently substitutes rights-restricted UK content instead of erroring. That
// cost was put to mazda and accepted for degraded mode only (decision 2).
const LIVE_HLS_BASE_URL_WW = process.env.RADIOBOX_LIVE_HLS_BASE_URL_WW
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/cfs'

/** Which live simulcast feed to resolve against. `ww` is degraded mode. */
export type LiveFeed = 'uk' | 'ww'

// Both live-radio and on-demand use the same pc/cvid URL shape. The whole
// CVID is one path segment — note urn:bbc:pips:pid: is the prefix, not a
// separate segment; BBC returns selectionunavailable if split incorrectly.
// The pc/cvid shape works anonymously to UK-eligible IPs and returns signed
// time-limited HLS/DASH URLs (Akamai __gda__ or Cloudfront Expires/Signature).
// The legacy mediaset/apple-ipad-hls/vpid shape was auth-gated and returned
// selectionunavailable for nearly all on-demand brand episodes. See the
// audio-mediaselector-pc-cvid-shape OpenSpec change for the discovery details.
const MEDIA_SELECTOR_BASE_URL =
  'https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:'

const LIVE_MEDIA_SELECTOR_URL = MEDIA_SELECTOR_BASE_URL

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

export function deterministicLiveDashUrl(stationId: string, feed: LiveFeed = 'uk'): string {
  const base = feed === 'ww' ? LIVE_HLS_BASE_URL_WW : LIVE_HLS_BASE_URL
  return `${base.replace(/\/$/, '')}/${stationId}.m3u8`
}

/**
 * Read the feed back off an already-resolved live URL.
 *
 * The feed a rewind must use is the feed the CURRENT SESSION was resolved
 * with, not a fresh readiness check: readiness can flip mid-session and mixing
 * the two feeds inside one session is the thing to avoid. Defaults to 'uk' for
 * anything unrecognised, so a WW base can never leak into the healthy path by
 * accident. When an operator points RADIOBOX_LIVE_HLS_BASE_URL at the WW base
 * for a regression run, both bases are equal and everything reports 'uk' by
 * name while being WW by value — which is the correct answer for that setup.
 */
export function liveFeedOfUrl(url: string): LiveFeed {
  const ww = LIVE_HLS_BASE_URL_WW.replace(/\/$/, '')
  const uk = LIVE_HLS_BASE_URL.replace(/\/$/, '')
  if (ww !== uk && url.startsWith(ww)) return 'ww'
  return 'uk'
}

/**
 * Resolve a live-radio station to a playable stream URL.
 *
 * Returns BBC's master live HLS URL (the normal forward-only sliding-window
 * feed). The local manifest-shim URL is reserved for rewind operations and
 * is wired in by the /seek handler when needed (see D9).
 *
 * Try BBC MediaSelector with the supplied cookies. When the bbc-netns egress
 * is UK-eligible (X-Ip_is_uk_combined: yes), MediaSelector may return
 * selectionunavailable because the resolver doesn't carry a BBC Sounds
 * Bearer JWT. Fall back to the deterministic UK Akamai URL in that case —
 * IP eligibility alone suffices for segment delivery.
 */
export async function resolveLiveRadio(
  stationId: string,
  label: string,
  cookieHeader?: string,
  feed: LiveFeed = 'uk',
  opts: { skipMediaSelector?: boolean } = {},
): Promise<Resolved> {
  // Degraded mode goes straight to the deterministic WW manifest and never
  // calls MediaSelector. Two reasons, both measured from a non-UK IP:
  //   - MediaSelector answers `selectionunavailable` for most stations there
  //     (radio 4 and radio 2 both refuse), so the call is a round trip we
  //     expect to fail — and this is the latency-sensitive voice path.
  //   - Any *other* upstream error would re-throw below rather than fall back,
  //     which would defeat the whole point of the fallback.
  //
  // `skipMediaSelector` does the same for a UK choice made on the readiness-
  // timeout rule (.scratch/bbc-live-stall-recovery/03): MediaSelector is an
  // unbounded fetch over the tunnel that just timed out, and its failure
  // would pre-empt /play's WW fallback. The deterministic UK URL is what the
  // selectionunavailable branch below already serves on IP eligibility alone.
  if (feed === 'ww' || opts.skipMediaSelector) {
    return {
      tier: 'tier2',
      title: label,
      stream_url: deterministicLiveDashUrl(stationId, feed),
      programme_id: null,
      vpid: null,
      expires_at: null,
    }
  }

  try {
    return await resolveLiveViaMediaSelector(stationId, label, cookieHeader)
  } catch (error) {
    if (error instanceof ResolverError && /selectionunavailable/i.test(error.message)) {
      return {
        tier: 'tier2',
        title: label,
        stream_url: deterministicLiveDashUrl(stationId, feed),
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
  return resolveFromMediaSelector(url, label, stationId, 'pc', cookieHeader, 'live')
}

// page_vpid (the URL slug on /sounds/play/<vpid>) differs from media_vpid (the
// VPID embedded in the play page's playable_item JSON). Only media_vpid works
// in MediaSelector; callers must extract it via the playable_item regex before
// calling here. Do NOT collapse the two — they are distinct for many programmes.
export async function resolveOnDemand(
  vpid: string,
  label: string,
): Promise<Resolved> {
  const url = `${MEDIA_SELECTOR_BASE_URL}${vpid}/format/json/cors/1`
  return resolveFromMediaSelector(url, label, vpid, 'pc', undefined, 'on-demand')
}

async function resolveFromMediaSelector(
  url: string,
  label: string,
  id: string,
  mediaset: string,
  cookieHeader: string | undefined,
  kind: 'live' | 'on-demand',
): Promise<Resolved> {
  const headers: Record<string, string> = {}
  if (cookieHeader) {
    headers.Cookie = cookieHeader
  }
  const turnId = currentTurnId()
  if (turnId) headers['X-Radiobox-Turn'] = turnId

  const startMs = Date.now()
  const response = await fetch(url, { headers })
  const durationMs = Date.now() - startMs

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
    throw new ResolverError('upstream_bad', 502, `MediaSelector returned malformed JSON for ${id}: ${errorMessage(error)}`)
  }

  // BBC returns a top-level `result` field (e.g. "selectionunavailable",
  // "tokeninvalid") instead of `media` when the request fails. Log the fields
  // so the next BBC API change is observable without re-running the spike.
  // For live radio, resolveLiveRadio catches selectionunavailable and falls
  // back to the deterministic UK Akamai URL.
  const resultField = (payload as { result?: string }).result
    ?? (payload as MediaSelectorResponse).errors?.find(e => e?.id)?.id
  if (resultField) {
    const reason = `MediaSelector(mediaset=${mediaset},result=${resultField}) for vpid=${id}`
    console.warn(JSON.stringify({
      level: 'warn',
      msg: 'MediaSelector returned non-success',
      mediaset,
      vpid: id,
      bbc_result: resultField,
      request_url: url,
      duration_ms: durationMs,
    }))
    throw new ResolverError('upstream_bad', 502, reason)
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
