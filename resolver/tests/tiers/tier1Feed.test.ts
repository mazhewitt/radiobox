import { describe, expect, it, vi, beforeEach } from 'vitest'
import { fetchProgrammeFeed, resolvePodcast, resetFeedCacheForTests } from '../../src/tiers/tier1Rss.js'
import { ResolverError } from '../../src/types.js'

// Three items covering: guid with the `urn:bbc:podcast:` prefix, ppg:canonical
// as the alternative pid carrier, an unusable guid, "MM:SS" / "H:MM:SS" /
// plain-seconds durations, a missing subtitle, an unparseable pubDate, and an
// item with no enclosure whose <link> must be used instead.
const FEED_FIXTURE = `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
  <channel>
    <title>More or Less</title>
    <item>
      <guid isPermaLink="false">urn:bbc:podcast:m001abcd</guid>
      <title>Newest episode</title>
      <itunes:subtitle>How many is a lot?</itunes:subtitle>
      <pubDate>Wed, 03 Sep 2026 12:00:00 +0000</pubDate>
      <itunes:duration>20:34</itunes:duration>
      <enclosure url="https://podcasts.files.bbci.co.uk/newest.mp3" type="audio/mpeg" />
    </item>
    <item>
      <ppg:canonical>w3ct1234</ppg:canonical>
      <title>Middle episode</title>
      <pubDate>not a date at all</pubDate>
      <itunes:duration>1234</itunes:duration>
      <link>https://podcasts.files.bbci.co.uk/middle.mp3</link>
    </item>
    <item>
      <guid isPermaLink="true">https://www.bbc.co.uk/programmes/!!</guid>
      <title>Oldest episode</title>
      <itunes:subtitle>Third</itunes:subtitle>
      <pubDate>Mon, 01 Sep 2026 06:30:00 +0000</pubDate>
      <itunes:duration>1:02:03</itunes:duration>
    </item>
    <item>
      <guid isPermaLink="false">urn:bbc:podcast:m001dead</guid>
      <title>Silent episode</title>
    </item>
  </channel>
</rss>`

function stubFeed(xml = FEED_FIXTURE) {
  vi.stubGlobal('fetch', vi.fn(async () => new Response(xml, { status: 200 })))
}

describe('tier1Rss.fetchProgrammeFeed', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    resetFeedCacheForTests()
  })

  it('maps every feed item, newest-first, without sorting', async () => {
    stubFeed()

    const feed = await fetchProgrammeFeed('p02nrsln')

    expect(feed.programmeId).toBe('p02nrsln')
    expect(feed.items.map((i) => i.title)).toEqual([
      'Newest episode',
      'Middle episode',
      'Oldest episode',
      'Silent episode',
    ])
  })

  it('extracts the episode pid from a urn guid, from ppg:canonical, and null otherwise', async () => {
    stubFeed()

    const feed = await fetchProgrammeFeed('p02nrsln')

    expect(feed.items[0].episode_pid).toBe('m001abcd')
    expect(feed.items[1].episode_pid).toBe('w3ct1234')
    expect(feed.items[2].episode_pid).toBeNull()
  })

  it('parses itunes:duration in MM:SS, plain-seconds and H:MM:SS forms', async () => {
    stubFeed()

    const feed = await fetchProgrammeFeed('p02nrsln')

    expect(feed.items.map((i) => i.duration_s)).toEqual([20 * 60 + 34, 1234, 3600 + 2 * 60 + 3, null])
  })

  it('carries itunes:subtitle when present and null when absent', async () => {
    stubFeed()

    const feed = await fetchProgrammeFeed('p02nrsln')

    expect(feed.items[0].subtitle).toBe('How many is a lot?')
    expect(feed.items[1].subtitle).toBeNull()
  })

  it('parses pubDate to ISO-8601 and yields null when unparseable', async () => {
    stubFeed()

    const feed = await fetchProgrammeFeed('p02nrsln')

    expect(feed.items[0].published_at).toBe('2026-09-03T12:00:00.000Z')
    expect(feed.items[1].published_at).toBeNull()
  })

  it('falls back to <link> for the enclosure URL and is null when neither exists', async () => {
    stubFeed()

    const feed = await fetchProgrammeFeed('p02nrsln')

    expect(feed.items[0].enclosure_url).toBe('https://podcasts.files.bbci.co.uk/newest.mp3')
    expect(feed.items[1].enclosure_url).toBe('https://podcasts.files.bbci.co.uk/middle.mp3')
    expect(feed.items[2].enclosure_url).toBeNull()
  })

  it('raises the typed empty_feed miss for a feed with no items', async () => {
    stubFeed('<?xml version="1.0"?><rss version="2.0"><channel><title>Empty</title></channel></rss>')

    await expect(fetchProgrammeFeed('p02nrsln')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
      reason: 'empty_feed',
    })
  })

  it('raises the typed parse_failed miss for unparseable XML', async () => {
    stubFeed('<rss><channel><item attr="unterminated></item></channel></rss>')

    await expect(fetchProgrammeFeed('p02nrsln')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
      reason: 'parse_failed',
    })
  })
})

describe('tier1Rss.resolvePodcast episode selection', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    resetFeedCacheForTests()
  })

  it('still plays the newest item when no episode pid is given', async () => {
    stubFeed()

    const resolved = await resolvePodcast('p02nrsln', 'more or less')

    expect(resolved.stream_url).toBe('https://podcasts.files.bbci.co.uk/newest.mp3')
    expect(resolved.title).toBe('more or less — Newest episode')
  })

  // spec: content-resolution-service/chosen-candidate-with-an-episode-pid-resolves-that-episode
  // spec: episode-navigation/play-by-pid-selects-that-item
  it('plays the item matching a given episode pid instead of the newest', async () => {
    stubFeed()

    const resolved = await resolvePodcast('p02nrsln', 'more or less', 'w3ct1234')

    expect(resolved.stream_url).toBe('https://podcasts.files.bbci.co.uk/middle.mp3')
    expect(resolved.title).toBe('more or less — Middle episode')
  })

  // spec: episode-navigation/unknown-pid-is-a-typed-miss
  it('maps an episode pid that is not in the feed to a 404 unknown_entity miss', async () => {
    stubFeed()

    await expect(resolvePodcast('p02nrsln', 'more or less', 'm000zzzz')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'unknown_entity',
      status: 404,
      reason: 'unknown_episode',
    })
  })

  it('still reports no_enclosure when the selected episode has no playable URL', async () => {
    stubFeed()

    await expect(resolvePodcast('p02nrsln', 'more or less', 'm001dead')).rejects.toMatchObject<Partial<ResolverError>>({
      kind: 'upstream_bad',
      status: 502,
      reason: 'no_enclosure',
    })
  })
})
