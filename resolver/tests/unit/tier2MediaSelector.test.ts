/**
 * Unit tests for tier2MediaSelector.ts
 * Tasks 5.1 and 5.3
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

describe('resolveOnDemand — URL shape', () => {
  let fetchSpy: ReturnType<typeof vi.spyOn>
  let warnSpy: ReturnType<typeof vi.spyOn>

  beforeEach(() => {
    warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {})
  })

  afterEach(() => {
    vi.restoreAllMocks()
  })

  // 5.1 — URL builder emits pc/cvid shape, no auth headers
  it('5.1: builds pc/cvid URL and sends no Authorization or Cookie header', async () => {
    const vpid = 'm002vycq'
    const expectedUrl = `https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:${vpid}/format/json/cors/1`

    fetchSpy = vi.spyOn(global, 'fetch').mockResolvedValueOnce(
      new Response(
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
      ),
    )

    const { resolveOnDemand } = await import('../../src/tiers/tier2MediaSelector.js')
    await resolveOnDemand(vpid, 'PM')

    expect(fetchSpy).toHaveBeenCalledOnce()
    const [calledUrl, calledInit] = fetchSpy.mock.calls[0] as [string, RequestInit]

    expect(calledUrl).toBe(expectedUrl)

    // No Authorization or Cookie headers
    const headers = (calledInit?.headers ?? {}) as Record<string, string>
    expect(headers['Authorization']).toBeUndefined()
    expect(headers['Cookie']).toBeUndefined()
    expect(headers['cookie']).toBeUndefined()
  })

  // 5.3 — MediaSelector selectionunavailable emits structured warn log fields
  it('5.3: emits structured warn with mediaset/vpid/bbc_result/request_url on selectionunavailable', async () => {
    const vpid = 'm002vycq'

    fetchSpy = vi.spyOn(global, 'fetch').mockResolvedValueOnce(
      new Response(
        JSON.stringify({ result: 'selectionunavailable' }),
        { status: 404 },
      ),
    )

    const { resolveOnDemand } = await import('../../src/tiers/tier2MediaSelector.js')
    await expect(resolveOnDemand(vpid, 'PM')).rejects.toThrow('selectionunavailable')

    expect(warnSpy).toHaveBeenCalledOnce()
    const warnArg = JSON.parse(warnSpy.mock.calls[0][0] as string)
    expect(warnArg.mediaset).toBe('pc')
    expect(warnArg.vpid).toBe(vpid)
    expect(warnArg.bbc_result).toBe('selectionunavailable')
    expect(warnArg.request_url).toContain('mediaselector')
    expect(typeof warnArg.duration_ms).toBe('number')
  })

  // 5.3b — error message propagates in tried-array format
  it('5.3b: thrown error message follows MediaSelector(mediaset=pc,result=X) for vpid=Y format', async () => {
    const vpid = 'm002vycq'

    fetchSpy = vi.spyOn(global, 'fetch').mockResolvedValueOnce(
      new Response(
        JSON.stringify({ result: 'selectionunavailable' }),
        { status: 404 },
      ),
    )

    const { resolveOnDemand } = await import('../../src/tiers/tier2MediaSelector.js')
    await expect(resolveOnDemand(vpid, 'PM')).rejects.toThrow(
      `MediaSelector(mediaset=pc,result=selectionunavailable) for vpid=${vpid}`,
    )
  })
})
