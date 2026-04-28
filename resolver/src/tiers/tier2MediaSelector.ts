import { Resolved, ResolverError } from '../types.js'

const LIVE_DASH_BASE_URL = process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/uk/pc_hd_abr_v2/aks'

const MEDIA_SELECTOR_BASE_URL =
  'https://open.live.bbc.co.uk/mediaselector/6/select/version/2.0/format/json/mediaset/apple-ipad-hls/vpid'

const LIVE_MEDIA_SELECTOR_URL =
  'https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid'

interface MediaSelectorConnection {
  href?: string
  transferFormat?: string
  protocol?: string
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

export function deterministicLiveDashUrl(stationId: string): string {
  return `${LIVE_DASH_BASE_URL.replace(/\/$/, '')}/${stationId}.mpd`
}

export async function resolveLiveRadio(stationId: string, label: string): Promise<Resolved> {
  return {
    tier: 'tier2',
    title: label,
    stream_url: deterministicLiveDashUrl(stationId),
    programme_id: null,
    vpid: null,
    expires_at: null,
  }
}

export async function resolveLiveViaMediaSelector(
  stationId: string,
  label: string,
  cookieHeader?: string,
): Promise<Resolved> {
  const url = `${LIVE_MEDIA_SELECTOR_URL}/${stationId}/format/json/cors/1`
  return resolveFromMediaSelector(url, label, stationId, cookieHeader)
}

export async function resolveOnDemand(
  vpid: string,
  label: string,
  cookieHeader?: string,
): Promise<Resolved> {
  const url = `${MEDIA_SELECTOR_BASE_URL}/${vpid}`
  return resolveFromMediaSelector(url, label, vpid, cookieHeader)
}

async function resolveFromMediaSelector(
  url: string,
  label: string,
  id: string,
  cookieHeader?: string,
): Promise<Resolved> {
  const headers: Record<string, string> = {}
  if (cookieHeader) {
    headers.Cookie = cookieHeader
  }

  const response = await fetch(url, { headers })

  if (response.status === 404) {
    throw new ResolverError('unknown_entity', 404, `MediaSelector had no stream for ${id}`)
  }

  if (!response.ok) {
    throw new ResolverError('upstream_bad', 502, `MediaSelector returned HTTP ${response.status} for ${id}`)
  }

  let payload: MediaSelectorResponse
  try {
    payload = (await response.json()) as MediaSelectorResponse
  } catch (error) {
    throw new ResolverError('upstream_bad', 502, `MediaSelector returned malformed JSON for ${id}: ${error instanceof Error ? error.message : String(error)}`)
  }

  const streamUrl = firstPlayableHlsUrl(payload)
  if (!streamUrl) {
    const selectionUnavailable = payload.errors?.some((entry) => entry?.id === 'selectionunavailable')
    const reason = selectionUnavailable ? 'selectionunavailable' : 'no playable hls stream'
    throw new ResolverError('upstream_bad', 502, `MediaSelector returned ${reason} for ${id}`)
  }

  return {
    tier: 'tier3',
    title: label,
    stream_url: streamUrl,
    programme_id: null,
    vpid: id,
    expires_at: null,
  }
}
