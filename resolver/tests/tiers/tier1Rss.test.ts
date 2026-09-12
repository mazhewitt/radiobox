import { describe, expect, it, vi, beforeEach } from 'vitest'
import { resolvePodcast, fetchProgrammeFeed, resetFeedCacheForTests } from '../../src/tiers/tier1Rss.js'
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

describe('tier1Rss FeedItem.description', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    resetFeedCacheForTests()
  })

  const DESC_FIXTURE = `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd" xmlns:content="http://purl.org/rss/1.0/modules/content/">
  <channel>
    <item>
      <title>With description</title>
      <guid>urn:bbc:podcast:m000aaa1</guid>
      <description><![CDATA[<p>Tim &amp; the <b>card shuffles</b>.</p>
<p>Presenter: Tim Harford &#8211; ok</p>]]></description>
    </item>
    <item>
      <title>Summary only</title>
      <guid>urn:bbc:podcast:m000aaa2</guid>
      <itunes:summary>Plain &amp; simple</itunes:summary>
    </item>
    <item>
      <title>Encoded only</title>
      <guid>urn:bbc:podcast:m000aaa3</guid>
      <content:encoded><![CDATA[<div>Only encoded</div>]]></content:encoded>
    </item>
    <item>
      <title>Blank description</title>
      <guid>urn:bbc:podcast:m000aaa4</guid>
      <description><![CDATA[<p> </p>]]></description>
    </item>
    <item>
      <title>No description</title>
      <guid>urn:bbc:podcast:m000aaa5</guid>
    </item>
    <item>
      <title>Both description and summary (the live feed's shape)</title>
      <guid>urn:bbc:podcast:m000aaa6</guid>
      <itunes:summary>SUMMARY must lose</itunes:summary>
      <description><![CDATA[<p>DESCRIPTION wins</p>]]></description>
      <content:encoded><![CDATA[<p>ENCODED must lose</p>]]></content:encoded>
    </item>
    <item>
      <title>Literal angle brackets in prose</title>
      <guid>urn:bbc:podcast:m000aaa7</guid>
      <description><![CDATA[<p>Is 18 < 24 and 3 > 2? <em>Yes</em>.</p>]]></description>
    </item>
  </channel>
</rss>`

  it('strips markup, decodes entities, falls back and nulls the empty cases', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response(DESC_FIXTURE, { status: 200 })))

    const { items } = await fetchProgrammeFeed('b006qshd')

    expect(items.map((i) => i.description)).toEqual([
      'Tim & the card shuffles. Presenter: Tim Harford – ok',
      'Plain & simple',
      'Only encoded',
      null,
      null,
      'DESCRIPTION wins',
      'Is 18 < 24 and 3 > 2? Yes.',
    ])
  })
})
