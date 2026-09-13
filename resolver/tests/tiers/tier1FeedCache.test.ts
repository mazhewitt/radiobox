/**
 * The 60 s programme-feed cache lives in `tier1Rss.fetchProgrammeFeed`, so the
 * episode listing route and the play path (`resolvePodcast`) share ONE fetch
 * per programme per TTL. Measured cost of not sharing it: a cold listing
 * (1.37 s for the 2.7 MB More or Less feed) immediately followed by a
 * `POST /play/chosen` that re-fetched the same feed (tier1 span 1162 ms).
 */
import { describe, expect, it, vi, beforeEach, afterEach } from 'vitest'
import {
  fetchProgrammeFeed,
  resolvePodcast,
  configureFeedCache,
  resetFeedCacheForTests,
} from '../../src/tiers/tier1Rss.js'
import { ResolverError } from '../../src/types.js'

const PROGRAMME = 'b006qshd'

const RSS = `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
  <channel>
    <title>More or Less</title>
    <item>
      <title>Episode 1</title>
      <guid>urn:bbc:podcast:m000zz01</guid>
      <enclosure url="https://podcasts.files.bbci.co.uk/m000zz01.mp3" type="audio/mpeg" />
    </item>
  </channel>
</rss>`

let fetchStub: ReturnType<typeof vi.spyOn>

beforeEach(() => {
  resetFeedCacheForTests()
  fetchStub = vi.spyOn(global, 'fetch').mockImplementation(async () => new Response(RSS, { status: 200 }))
})

afterEach(() => {
  fetchStub.mockRestore()
  resetFeedCacheForTests()
})

describe('tier1Rss feed cache', () => {
  it('serves a second fetchProgrammeFeed within the TTL from cache and refetches past it', async () => {
    let now = 1_000_000
    configureFeedCache({ now: () => now })

    await fetchProgrammeFeed(PROGRAMME)
    expect(fetchStub).toHaveBeenCalledTimes(1)

    // Five minutes later is still served from cache: a turn after a few
    // minutes' silence must not re-parse the feed cold (2.2–2.8 s on the Pi).
    now += 5 * 60_000
    const cached = await fetchProgrammeFeed(PROGRAMME)
    expect(fetchStub).toHaveBeenCalledTimes(1)
    expect(cached.items[0].episode_pid).toBe('m000zz01')

    now += 5 * 60_000 + 1_000
    await fetchProgrammeFeed(PROGRAMME)
    expect(fetchStub).toHaveBeenCalledTimes(2)
  })

  it('keys the cache by programme id', async () => {
    await fetchProgrammeFeed(PROGRAMME)
    await fetchProgrammeFeed('b006qykl')
    expect(fetchStub).toHaveBeenCalledTimes(2)
  })

  it('does not refetch the feed when resolvePodcast follows a listing fetch inside the TTL', async () => {
    await fetchProgrammeFeed(PROGRAMME)
    const resolved = await resolvePodcast(PROGRAMME, 'More or Less', 'm000zz01')
    expect(fetchStub).toHaveBeenCalledTimes(1)
    expect(resolved.stream_url).toBe('https://podcasts.files.bbci.co.uk/m000zz01.mp3')
  })

  it('never caches a failed fetch — the next call refetches', async () => {
    fetchStub.mockImplementationOnce(async () => new Response('nope', { status: 503 }))
    fetchStub.mockImplementationOnce(async () => new Response('nope', { status: 503 }))
    await expect(fetchProgrammeFeed(PROGRAMME)).rejects.toBeInstanceOf(ResolverError)
    const calls = fetchStub.mock.calls.length

    const feed = await fetchProgrammeFeed(PROGRAMME)
    expect(feed.items).toHaveLength(1)
    expect(fetchStub.mock.calls.length).toBeGreaterThan(calls)
  })

  it('dedupes concurrent cold callers onto one in-flight fetch', async () => {
    let release: () => void = () => {}
    const gate = new Promise<void>((resolve) => {
      release = resolve
    })
    fetchStub.mockImplementation(async () => {
      await gate
      return new Response(RSS, { status: 200 })
    })

    const listing = fetchProgrammeFeed(PROGRAMME)
    const play = resolvePodcast(PROGRAMME, 'More or Less')
    release()
    const [feed, resolved] = await Promise.all([listing, play])

    expect(fetchStub).toHaveBeenCalledTimes(1)
    expect(feed.items[0].episode_pid).toBe('m000zz01')
    expect(resolved.episode_pid).toBe('m000zz01')
  })

  it('clears the in-flight entry after a failure so a later call can retry', async () => {
    fetchStub.mockImplementation(async () => {
      throw new Error('connection refused')
    })
    await expect(fetchProgrammeFeed(PROGRAMME)).rejects.toBeInstanceOf(ResolverError)

    fetchStub.mockImplementation(async () => new Response(RSS, { status: 200 }))
    const feed = await fetchProgrammeFeed(PROGRAMME)
    expect(feed.items).toHaveLength(1)
  })
})
