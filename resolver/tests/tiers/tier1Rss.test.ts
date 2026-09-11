import { describe, expect, it, vi, beforeEach } from 'vitest'
import { resolvePodcast, resetFeedCacheForTests } from '../../src/tiers/tier1Rss.js'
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
    resetFeedCacheForTests()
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

  // ── new: reason-tagged failure cases (RED step — source changes not yet shipped) ──

  it('tags a 404 with reason not_found and does not retry', async () => {
    const fetchMock = vi.fn(async () => new Response('missing', { status: 404 }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(resolvePodcast('does-not-exist', 'unknown')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'unknown_entity',
      status: 404,
      reason: 'not_found',
    })
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it('tags a persistent network throw with reason fetch_failed after 2 attempts', async () => {
    const fetchMock = vi.fn().mockRejectedValue(new TypeError('fetch failed'))
    vi.stubGlobal('fetch', fetchMock)

    await expect(resolvePodcast('b006qykl', 'in our time')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
      reason: 'fetch_failed',
    })
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('tags a persistent 503 with reason http_error after 2 attempts', async () => {
    const fetchMock = vi.fn().mockResolvedValue(new Response('upstream down', { status: 503 }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(resolvePodcast('b006qykl', 'in our time')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
      reason: 'http_error',
    })
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('tags a body read failure that persists on both attempts with reason body_read_failed', async () => {
    const makeBroken = () => new Response(
      new ReadableStream({ start(c) { c.error(new TypeError('terminated')) } }),
      { status: 200 },
    )
    const fetchMock = vi.fn().mockResolvedValue(makeBroken())
    vi.stubGlobal('fetch', fetchMock)

    await expect(resolvePodcast('b006qykl', 'in our time')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
      reason: 'body_read_failed',
    })
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('retries a body read failure once and succeeds on the second attempt', async () => {
    // Attempt 1 is a real 200 whose body stream errors mid-read — the same
    // shape as a dropped connection after headers, not a hand-shaped stub.
    const broken = new Response(
      new ReadableStream({ start(c) { c.error(new TypeError('terminated')) } }),
      { status: 200 },
    )
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(broken)
      .mockResolvedValue(new Response(RSS_FIXTURE, { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    const resolved = await resolvePodcast('b006qykl', 'in our time')

    expect(resolved.stream_url).toBe('https://podcasts.files.bbci.co.uk/p0xyz123.mp3')
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('tags unparseable XML with reason parse_failed', async () => {
    // fast-xml-parser is lenient: truncation alone does NOT throw (see the
    // next test). An unterminated attribute value does — verified against the
    // installed parser rather than assumed.
    const fetchMock = vi.fn(async () =>
      new Response('<rss><channel><item attr="unterminated></item></channel></rss>', { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(resolvePodcast('b006qykl', 'in our time')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
      reason: 'parse_failed',
    })
  })

  it('tags a truncated-but-parseable feed with reason no_enclosure, not parse_failed', async () => {
    // The leading hypothesis for the production incident is a partial body
    // read. This is what that looks like once it reaches the parser: the
    // fragment parses fine, so the cause code must come from the missing
    // enclosure, and `parse_failed` must NOT absorb it.
    const fetchMock = vi.fn(async () => new Response('<rss><channel><item><title>Broken', { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(resolvePodcast('b006qykl', 'in our time')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
      reason: 'no_enclosure',
    })
  })

  it('tags an empty feed with reason empty_feed', async () => {
    const fetchMock = vi.fn(async () =>
      new Response('<?xml version="1.0"?><rss version="2.0"><channel><title>Empty</title></channel></rss>', { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(resolvePodcast('b006qykl', 'in our time')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
      reason: 'empty_feed',
    })
  })

  it('tags an item with no enclosure and no string link with reason no_enclosure', async () => {
    const fetchMock = vi.fn(async () =>
      new Response('<?xml version="1.0"?><rss version="2.0"><channel><item><title>No Audio</title></item></channel></rss>', { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(resolvePodcast('b006qykl', 'in our time')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
      reason: 'no_enclosure',
    })
  })
})
