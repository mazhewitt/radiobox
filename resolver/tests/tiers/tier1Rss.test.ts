import { describe, expect, it, vi, beforeEach } from 'vitest'
import { resolvePodcast } from '../../src/tiers/tier1Rss.js'
import { ResolverError } from '../../src/types.js'

const RSS_FIXTURE = `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
  <channel>
    <title>In Our Time</title>
    <item>
      <title>Episode 1</title>
      <enclosure url="https://podcasts.files.bbci.co.uk/p0xyz123.mp3" type="audio/mpeg" />
    </item>
  </channel>
</rss>`

describe('tier1Rss.resolvePodcast', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
  })

  it('returns latest enclosure URL from RSS', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response(RSS_FIXTURE, { status: 200 })))

    const resolved = await resolvePodcast('b006qykl', 'in our time')

    expect(resolved.tier).toBe('tier1')
    expect(resolved.programme_id).toBe('b006qykl')
    expect(resolved.stream_url).toBe('https://podcasts.files.bbci.co.uk/p0xyz123.mp3')
    expect(resolved.title).toContain('Episode 1')
  })

  it('maps missing podcast feed to unknown_entity', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response('missing', { status: 404 })))

    await expect(resolvePodcast('does-not-exist', 'unknown')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'unknown_entity',
      status: 404,
    })
  })

  it('maps upstream 5xx to upstream_bad', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response('upstream down', { status: 503 })))

    await expect(resolvePodcast('b006qykl', 'in our time')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
    })
  })

  it('retries once after a transient network failure and succeeds', async () => {
    const fetchMock = vi.fn()
      .mockRejectedValueOnce(new TypeError('fetch failed'))
      .mockResolvedValueOnce(new Response(RSS_FIXTURE, { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    const resolved = await resolvePodcast('b007qlvb', "woman's hour")

    expect(fetchMock).toHaveBeenCalledTimes(2)
    expect(resolved.stream_url).toBe('https://podcasts.files.bbci.co.uk/p0xyz123.mp3')
  })

  it('retries once after a transient 5xx and succeeds', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(new Response('blip', { status: 502 }))
      .mockResolvedValueOnce(new Response(RSS_FIXTURE, { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    const resolved = await resolvePodcast('b007qlvb', "woman's hour")

    expect(fetchMock).toHaveBeenCalledTimes(2)
    expect(resolved.tier).toBe('tier1')
  })

  it('gives up after the single retry and maps to upstream_bad', async () => {
    const fetchMock = vi.fn().mockRejectedValue(new TypeError('fetch failed'))
    vi.stubGlobal('fetch', fetchMock)

    await expect(resolvePodcast('b007qlvb', "woman's hour")).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
    })
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('does not retry a 404 (deterministic miss)', async () => {
    const fetchMock = vi.fn(async () => new Response('missing', { status: 404 }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(resolvePodcast('does-not-exist', 'unknown')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'unknown_entity',
    })
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })
})
