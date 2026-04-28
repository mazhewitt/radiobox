import { describe, expect, it, vi, beforeEach } from 'vitest'
import {
  deterministicLiveDashUrl,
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

describe('tier2MediaSelector', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
  })

  it('builds deterministic DASH manifest URL byte-for-byte', async () => {
    expect(deterministicLiveDashUrl('bbc_radio_fourfm')).toBe(
      'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.mpd',
    )

    const resolved = await resolveLiveRadio('bbc_radio_fourfm', 'radio4')
    expect(resolved.tier).toBe('tier2')
    expect(resolved.stream_url).toBe(
      'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.mpd',
    )
  })

  it('resolves on-demand media selector payload to first playable HLS URL', async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify(MEDIA_SELECTOR_FIXTURE), { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    const resolved = await resolveOnDemand('b01b8xkp', 'desert island discs', 'BBC-SESSION=abc')

    expect(resolved.tier).toBe('tier3')
    expect(resolved.stream_url).toBe('https://example.invalid/live/master.m3u8')
    expect(resolved.vpid).toBe('b01b8xkp')

    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(url).toContain('/vpid/b01b8xkp')
    expect((init.headers as Record<string, string>).Cookie).toBe('BBC-SESSION=abc')
  })

  it('maps selectionunavailable response to upstream_bad for retry handling', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ errors: [{ id: 'selectionunavailable' }] }), { status: 200 })))

    await expect(resolveOnDemand('b01b8xkp', 'desert island discs')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
    })
  })
})
