import { describe, expect, it, vi, beforeEach, afterEach } from 'vitest'
import {
  deterministicLiveDashUrl,
  liveFeedOfUrl,
  pickLiveStreamUrl,
  resolveLiveRadio,
  resolveOnDemand,
} from '../../src/tiers/tier2MediaSelector.js'
import { ResolverError } from '../../src/types.js'
import { resolveStationId } from '../../src/catalog.js'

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
    // Per D9 (two-mode shim), initial live playback uses BBC's master URL.
    // The local shim URL is wired in only when the user rewinds.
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

  // ── degraded mode (.scratch/bbc-vpn-uk-exit-blocked/03) ────────────────────
  // When the VPN exit is not UK-eligible, live radio falls back to BBC's
  // international (WW) feed instead of failing the turn. Measured 2026-08-06
  // from a Swiss IP: the UK Akamai path 403s on segments while this Cloudfront
  // path serves 200 for radio 4, world service, radio 2 and 6 music.

  it('builds the deterministic WW manifest URL when the ww feed is requested', () => {
    expect(deterministicLiveDashUrl('bbc_radio_fourfm', 'ww')).toBe(
      'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/cfs/bbc_radio_fourfm.m3u8',
    )
  })

  it('defaults to the UK feed when no feed is given, so the healthy path is unchanged', () => {
    expect(deterministicLiveDashUrl('bbc_radio_fourfm')).toBe(
      deterministicLiveDashUrl('bbc_radio_fourfm', 'uk'),
    )
  })

  // spec: content-resolution/vpn-is-not-available-live-radio-degrades-to-the-international-feed
  it('resolveLiveRadio on the ww feed returns the WW URL without calling MediaSelector', async () => {
    // MediaSelector answers `selectionunavailable` for most stations from a
    // non-UK IP (measured: radio 4 and radio 2 both refuse), so calling it in
    // degraded mode is a round-trip that is expected to fail. Going straight to
    // the deterministic WW URL also removes the risk that a non-
    // selectionunavailable upstream error re-throws and kills the fallback.
    const fetchMock = vi.fn(async () => new Response('should not be called', { status: 500 }))
    vi.stubGlobal('fetch', fetchMock)

    const resolved = await resolveLiveRadio('bbc_radio_fourfm', 'Radio 4', undefined, 'ww')

    expect(resolved.tier).toBe('tier2')
    expect(resolved.title).toBe('Radio 4')
    expect(resolved.stream_url).toBe(
      'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/cfs/bbc_radio_fourfm.m3u8',
    )
    expect(fetchMock).not.toHaveBeenCalled()
  })

  // .scratch/bbc-live-stall-recovery/03: a UK choice made on the readiness-
  // timeout rule must not make an unbounded MediaSelector call over the tunnel
  // that just timed out, and a MediaSelector failure must not pre-empt /play's
  // WW fallback. It goes straight to the deterministic UK URL.
  it('resolveLiveRadio with skipMediaSelector returns the deterministic UK URL without calling MediaSelector', async () => {
    const fetchMock = vi.fn(async () => { throw new Error('MediaSelector must not be reached') })
    vi.stubGlobal('fetch', fetchMock)

    const resolved = await resolveLiveRadio('bbc_radio_fourfm', 'Radio 4', undefined, 'uk', { skipMediaSelector: true })

    expect(resolved.stream_url).toBe(
      'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.m3u8',
    )
    expect(fetchMock).not.toHaveBeenCalled()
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

  // ── merged from tests/unit/tier2MediaSelector.test.ts (tasks 5.1, 5.3) ─────

  it('5.1: builds the pc/cvid on-demand URL byte-for-byte and sends no Authorization or Cookie header', async () => {
    const vpid = 'm002vycq'
    const expectedUrl = `https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:${vpid}/format/json/cors/1`

    const fetchMock = vi.fn(async () => new Response(
      JSON.stringify({
        media: [
          {
            connection: [
              {
                href: 'https://example.akamaized.net/hls/live/segment.m3u8?__gda__=123',
                transferFormat: 'hls',
                protocol: 'https',
                supplier: 'akamai_nonbidi',
                dpw: 0,
              },
            ],
          },
        ],
      }),
      { status: 200 },
    ))
    vi.stubGlobal('fetch', fetchMock)

    await resolveOnDemand(vpid, 'PM')

    expect(fetchMock).toHaveBeenCalledOnce()
    const [calledUrl, calledInit] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]

    expect(calledUrl).toBe(expectedUrl)

    const headers = (calledInit?.headers ?? {}) as Record<string, string>
    expect(headers['Authorization']).toBeUndefined()
    expect(headers['Cookie']).toBeUndefined()
    expect(headers['cookie']).toBeUndefined()
  })

  it('5.3: emits structured warn with mediaset/vpid/bbc_result/request_url on selectionunavailable', async () => {
    const vpid = 'm002vycq'
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {})

    vi.stubGlobal('fetch', vi.fn(async () => new Response(
      JSON.stringify({ result: 'selectionunavailable' }),
      { status: 404 },
    )))

    await expect(resolveOnDemand(vpid, 'PM')).rejects.toThrow('selectionunavailable')

    expect(warnSpy).toHaveBeenCalledOnce()
    const warnArg = JSON.parse(warnSpy.mock.calls[0][0] as string)
    expect(warnArg.mediaset).toBe('pc')
    expect(warnArg.vpid).toBe(vpid)
    expect(warnArg.bbc_result).toBe('selectionunavailable')
    expect(warnArg.request_url).toContain('mediaselector')
    expect(typeof warnArg.duration_ms).toBe('number')
  })

  it('5.3b: thrown error message follows MediaSelector(mediaset=pc,result=X) for vpid=Y format', async () => {
    const vpid = 'm002vycq'
    vi.spyOn(console, 'warn').mockImplementation(() => {})

    vi.stubGlobal('fetch', vi.fn(async () => new Response(
      JSON.stringify({ result: 'selectionunavailable' }),
      { status: 404 },
    )))

    await expect(resolveOnDemand(vpid, 'PM')).rejects.toThrow(
      `MediaSelector(mediaset=pc,result=selectionunavailable) for vpid=${vpid}`,
    )
  })
})

// ── liveFeedOfUrl — read the feed back off a resolved live URL ───────────────
// The feed a rewind must use is the feed the CURRENT SESSION was resolved
// with, not a fresh readiness check (readiness can flip mid-session and mixing
// feeds inside one session is the thing to avoid). See
// .scratch/bbc-vpn-uk-exit-blocked/03 follow-on 1.

describe('liveFeedOfUrl', () => {
  it('reports uk for a URL on the UK base', () => {
    expect(liveFeedOfUrl(deterministicLiveDashUrl('bbc_radio_fourfm', 'uk'))).toBe('uk')
  })

  it('reports ww for a URL on the WW base', () => {
    expect(liveFeedOfUrl(deterministicLiveDashUrl('bbc_radio_fourfm', 'ww'))).toBe('ww')
  })

  it('tolerates a trailing slash on the base', () => {
    const wwBase = deterministicLiveDashUrl('x', 'ww').replace(/\/x\.m3u8$/, '')
    expect(liveFeedOfUrl(`${wwBase}//bbc_radio_two.m3u8`)).toBe('ww')
  })

  it('reports uk for an unrelated URL (default, never a WW leak)', () => {
    expect(liveFeedOfUrl('https://podcast.example.com/episode.mp3')).toBe('uk')
    expect(liveFeedOfUrl('http://127.0.0.1:3000/live-shim/bbc_radio_fourfm.m3u8')).toBe('uk')
  })
})

describe('live radio without the SSH SOCKS tunnel', () => {
  const PROXY_VARS = ['SOCKS_PROXY', 'ALL_PROXY', 'all_proxy', 'HTTPS_PROXY', 'https_proxy', 'HTTP_PROXY', 'http_proxy']

  beforeEach(() => {
    vi.restoreAllMocks()
    for (const name of PROXY_VARS) vi.stubEnv(name, undefined as unknown as string)
  })

  afterEach(() => {
    vi.unstubAllEnvs()
    vi.unstubAllGlobals()
  })

  // spec: live-radio/socks-proxy-absence-does-not-block-live-radio-resolution
  it('maps radio4 to bbc_radio_fourfm and derives the live UK HLS URL with no SOCKS proxy configured', async () => {
    for (const name of PROXY_VARS) expect(process.env[name]).toBeUndefined()
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) =>
      new Response(JSON.stringify({ result: 'selectionunavailable' }), { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    const stationId = resolveStationId('radio4')
    expect(stationId).toBe('bbc_radio_fourfm')

    const resolved = await resolveLiveRadio(stationId!, 'BBC Radio 4')
    expect(resolved.tier).toBe('tier2')
    expect(resolved.stream_url).toBe(
      'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.m3u8',
    )
    // No request was routed through a proxy: the only call is a plain fetch to MediaSelector.
    for (const [url, init] of fetchMock.mock.calls) {
      expect(String(url)).toMatch(/^https:\/\/open\.live\.bbc\.co\.uk\/mediaselector\//)
      expect(JSON.stringify(init ?? {})).not.toMatch(/socks|proxy|dispatcher|agent/i)
    }
  })
})
