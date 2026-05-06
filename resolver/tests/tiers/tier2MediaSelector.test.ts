import { describe, expect, it, vi, beforeEach } from 'vitest'
import {
  deterministicLiveDashUrl,
  pickLiveStreamUrl,
  resolveLiveRadio,
  resolveOnDemand,
} from '../../src/tiers/tier2MediaSelector.js'
import { ResolverError } from '../../src/types.js'

const MEDIA_SELECTOR_FIXTURE = {
  media: [
    {
      connection: [
        {
          transferFormat: 'hls',
          protocol: 'https',
          href: 'https://example.invalid/live/master.m3u8',
        },
      ],
    },
  ],
}

// Captured from a real BBC web-player session for live Radio 1: the response
// returns parallel cloudfront/akamai supplier alternatives at equal dpw, with
// http and https variants for each, in both HLS and DASH transfer formats.
const LIVE_MEDIA_SELECTOR_FIXTURE = {
  media: [
    {
      connection: [
        { dpw: 50, protocol: 'http', supplier: 'akamai_audio_live_uk', href: 'http://files.bbci.test/ak/bbc_radio_one.m3u8', transferFormat: 'hls' },
        { dpw: 50, protocol: 'https', supplier: 'akamai_audio_live_uk', href: 'https://files.bbci.test/aks/bbc_radio_one.m3u8', transferFormat: 'hls' },
        { dpw: 50, protocol: 'http', supplier: 'cloudfront_audio_live_uk', href: 'http://files.bbci.test/cf/bbc_radio_one.m3u8', transferFormat: 'hls' },
        { dpw: 50, protocol: 'https', supplier: 'cloudfront_audio_live_uk', href: 'https://files.bbci.test/cfs/bbc_radio_one.m3u8', transferFormat: 'hls' },
        { dpw: 50, protocol: 'http', supplier: 'akamai_audio_live_uk', href: 'http://files.bbci.test/ak/bbc_radio_one.mpd', transferFormat: 'dash' },
        { dpw: 50, protocol: 'https', supplier: 'akamai_audio_live_uk', href: 'https://files.bbci.test/aks/bbc_radio_one.mpd', transferFormat: 'dash' },
        { dpw: 50, protocol: 'http', supplier: 'cloudfront_audio_live_uk', href: 'http://files.bbci.test/cf/bbc_radio_one.mpd', transferFormat: 'dash' },
        { dpw: 50, protocol: 'https', supplier: 'cloudfront_audio_live_uk', href: 'https://files.bbci.test/cfs/bbc_radio_one.mpd', transferFormat: 'dash' },
      ],
    },
  ],
}

describe('tier2MediaSelector', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
  })

  it('builds deterministic HLS manifest URL byte-for-byte using the UK Akamai path', () => {
    // We use uk + aks (Akamai) and HLS:
    //   - With a UK-eligible dedicated IP, Akamai serves segments 200 with no
    //     Bearer JWT. The earlier belief that a JWT was required was wrong —
    //     the 403s were caused by Akamai-flagged NordVPN pool exits, not auth.
    //   - HLS over DASH because ffmpeg's DASH demuxer 404s on live-edge
    //     fragments while its HLS demuxer follows BBC's segment timeline cleanly.
    expect(deterministicLiveDashUrl('bbc_radio_fourfm')).toBe(
      'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.m3u8',
    )
  })

  it('pickLiveStreamUrl prefers https + akamai + hls from the BBC live response', () => {
    expect(pickLiveStreamUrl(LIVE_MEDIA_SELECTOR_FIXTURE)).toBe(
      'https://files.bbci.test/aks/bbc_radio_one.m3u8',
    )
  })

  it('pickLiveStreamUrl ranks cloudfront second when akamai is absent', () => {
    const cloudfrontOnly = {
      media: [
        {
          connection: [
            { dpw: 50, protocol: 'http', supplier: 'cloudfront_audio_live_uk', href: 'http://files.bbci.test/cf/bbc_radio_one.m3u8', transferFormat: 'hls' },
            { dpw: 50, protocol: 'https', supplier: 'cloudfront_audio_live_uk', href: 'https://files.bbci.test/cfs/bbc_radio_one.mpd', transferFormat: 'dash' },
          ],
        },
      ],
    }
    expect(pickLiveStreamUrl(cloudfrontOnly)).toBe('https://files.bbci.test/cfs/bbc_radio_one.mpd')
  })

  it('resolveLiveRadio calls MediaSelector with colon-joined CVID and picks the akamai HLS URL', async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify(LIVE_MEDIA_SELECTOR_FIXTURE), { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    const resolved = await resolveLiveRadio('bbc_radio_one', 'BBC Radio 1', 'BBC-SESSION=abc')

    expect(resolved.tier).toBe('tier2')
    expect(resolved.stream_url).toBe('https://files.bbci.test/aks/bbc_radio_one.m3u8')

    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe(
      'https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:bbc_radio_one/format/json/cors/1',
    )
    expect((init.headers as Record<string, string>).Cookie).toBe('BBC-SESSION=abc')
  })

  it('resolveLiveRadio falls back to the deterministic UK Akamai URL when MediaSelector returns selectionunavailable', async () => {
    // BBC's MediaSelector returns selectionunavailable for UK clients
    // that don't carry a BBC Sounds Bearer JWT (and we can't mint one
    // server-side). resolveLiveRadio should swallow that specific error
    // and hand back the deterministic UK Akamai URL so mpv can still play
    // using IP eligibility alone.
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ result: 'selectionunavailable', errors: [{ id: 'selectionunavailable' }] }), { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    const resolved = await resolveLiveRadio('bbc_radio_one', 'BBC Radio 1')
    expect(resolved.tier).toBe('tier2')
    expect(resolved.stream_url).toBe(
      'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks/bbc_radio_one.m3u8',
    )
  })

  it('resolveLiveRadio re-throws non-selectionunavailable upstream errors', async () => {
    const fetchMock = vi.fn(async () => new Response('boom', { status: 500 }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(resolveLiveRadio('bbc_radio_one', 'BBC Radio 1')).rejects.toBeInstanceOf(ResolverError)
  })

  it('resolves on-demand media selector payload to first playable HLS URL (pc/cvid shape, no cookies)', async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify(MEDIA_SELECTOR_FIXTURE), { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    const resolved = await resolveOnDemand('b01b8xkp', 'desert island discs')

    expect(resolved.tier).toBe('tier3')
    expect(resolved.stream_url).toBe('https://example.invalid/live/master.m3u8')
    expect(resolved.vpid).toBe('b01b8xkp')

    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    // New pc/cvid URL shape — no legacy apple-ipad-hls/vpid
    expect(url).toContain('/cvid/urn:bbc:pips:pid:b01b8xkp/')
    expect(url).not.toContain('apple-ipad-hls')
    // No Cookie header — on-demand path is anonymous
    expect((init.headers as Record<string, string>).Cookie).toBeUndefined()
  })

  it('maps selectionunavailable response to upstream_bad for retry handling', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ errors: [{ id: 'selectionunavailable' }] }), { status: 200 })))

    await expect(resolveOnDemand('b01b8xkp', 'desert island discs')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
    })
  })
})
