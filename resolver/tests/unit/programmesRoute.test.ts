/**
 * Unit tests for `registerProgrammesRoute` — `GET /programmes/:pid/episodes`.
 * Exercises the real route against a fixture More or Less RSS feed served by a
 * stubbed `global.fetch`, with a real `EpisodeMemory` in a tempdir. No network.
 */
import Fastify from 'fastify'
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { registerProgrammesRoute } from '../../src/programmesRoute.js'
import { configureFeedCache, resetFeedCacheForTests } from '../../src/tiers/tier1Rss.js'
import { EpisodeMemory } from '../../src/episodeMemory.js'
import { fixtureItems, fixtureRss } from './fixtures/moreOrLessFeed.js'

const PROGRAMME = 'b006qshd'

function newMemory(now?: () => Date): EpisodeMemory {
  const dir = mkdtempSync(join(tmpdir(), 'episode-memory-'))
  return new EpisodeMemory(join(dir, 'episode-memory.json'), undefined, now)
}

interface Opts {
  memory?: EpisodeMemory
  catalog?: { has(pid: string): boolean }
}

async function buildApp(opts: Opts = {}) {
  const app = Fastify()
  registerProgrammesRoute(app, {
    memory: opts.memory ?? newMemory(),
    catalog: opts.catalog ?? { has: (pid: string) => pid === PROGRAMME },
  })
  await app.ready()
  return app
}

let fetchStub: ReturnType<typeof vi.spyOn>

beforeEach(() => {
  resetFeedCacheForTests()
  fetchStub = vi
    .spyOn(global, 'fetch')
    .mockImplementation(async () => new Response(fixtureRss(), { status: 200 }))
})

afterEach(async () => {
  fetchStub.mockRestore()
  resetFeedCacheForTests()
})

describe('GET /programmes/:programme_id/episodes', () => {
  // spec: episode-navigation/listing-a-programme-returns-newest-first-with-flags
  it('lists newest-first, caps at 50 and joins memory flags', async () => {
    const items = fixtureItems()
    const memory = newMemory()
    // Newest item heard end-to-end; the third item part-heard at 840 s.
    memory.observe(items[0].pid, PROGRAMME, 1680, 1680)
    memory.markEof(items[0].pid)
    memory.observe(items[2].pid, PROGRAMME, 840, 1680)

    const app = await buildApp({ memory })
    const res = await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.programme_id).toBe(PROGRAMME)
    expect(body.episodes).toHaveLength(50)
    expect(body.episodes[0]).toMatchObject({
      episode_pid: items[0].pid,
      title: items[0].title,
      subtitle: items[0].subtitle,
      duration_s: 1680,
      heard: true,
      resume_from_s: 1680,
    })
    const published = body.episodes.map((e: any) => e.published_at)
    expect([...published].sort().reverse()).toEqual(published)
    expect(body.episodes[2]).toMatchObject({ heard: false, resume_from_s: 840 })
    expect(body.episodes[1]).toMatchObject({ heard: false, resume_from_s: null })
    expect('resume_from_s' in body.episodes[1]).toBe(true)
    await app.close()
  })

  // spec: episode-navigation/listing-a-programme-returns-newest-first-with-flags
  it('carries a markup-stripped description, null when the item has none', async () => {
    const items = fixtureItems()
    const app = await buildApp()
    const eps = (await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })).json().episodes
    // items[0] carries `<description><![CDATA[<p>… &amp; <b>statistics</b>.</p>]]></description>`
    expect(eps[0]).toMatchObject({
      episode_pid: items[0].pid,
      description: 'Episode 0 looks at card shuffles & statistics.',
    })
    // items[1] carries no <description> at all.
    expect(eps[1].episode_pid).toBe(items[1].pid)
    expect(eps[1].description).toBeNull()
    expect('description' in eps[1]).toBe(true)
    await app.close()
  })

  describe('?limit=', () => {
    // spec: episode-navigation/a-limit-raises-the-cap-for-a-whole-feed-search
    it('limit=2000 returns every entry with a pid, newest-first', async () => {
      const app = await buildApp()
      const res = await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes?limit=2000` })
      expect(res.statusCode).toBe(200)
      const eps = res.json().episodes
      expect(eps).toHaveLength(fixtureItems().length)
      const published = eps.map((e: any) => e.published_at)
      expect([...published].sort().reverse()).toEqual(published)
      expect(eps[0].episode_pid).toBe(fixtureItems()[0].pid)
      await app.close()
    })

    it('an absent limit still caps at 50', async () => {
      const app = await buildApp()
      const eps = (await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })).json().episodes
      expect(eps).toHaveLength(50)
      await app.close()
    })

    it('limit=5 caps at 5', async () => {
      const app = await buildApp()
      const eps = (
        await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes?limit=5` })
      ).json().episodes
      expect(eps).toHaveLength(5)
      await app.close()
    })

    // spec: episode-navigation/a-limit-raises-the-cap-for-a-whole-feed-search
    it.each(['0', '5000', '-1', '2.5', 'lots', ''])('limit=%s is 400 validation', async (value) => {
      const app = await buildApp()
      const res = await app.inject({
        method: 'GET',
        url: `/programmes/${PROGRAMME}/episodes?limit=${value}`,
      })
      expect(res.statusCode).toBe(400)
      expect(res.json().error.kind).toBe('validation')
      await app.close()
    })

    it('edition_of and limit compose: the limit applies after the edition filter', async () => {
      fetchStub.mockImplementation(async () => new Response(fixtureRss(fixtureItems(120)), { status: 200 }))
      const app = await buildApp()
      const all = (
        await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes?edition_of=m000zz00&limit=2000` })
      ).json().episodes
      expect(all).toHaveLength(60) // 120 items, half are m0…
      expect(all.every((e: any) => e.episode_pid.startsWith('m0'))).toBe(true)

      const capped = (
        await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes?edition_of=m000zz00&limit=3` })
      ).json().episodes
      expect(capped.map((e: any) => e.episode_pid)).toEqual(
        all.slice(0, 3).map((e: any) => e.episode_pid),
      )
      await app.close()
    })
  })

  // spec: episode-navigation/listing-a-programme-returns-newest-first-with-flags
  it('carries last_played_at on played entries and null elsewhere, through edition_of', async () => {
    const items = fixtureItems()
    const at = '2026-09-11T18:04:05.000Z'
    const memory = newMemory(() => new Date(at))
    // items[3] is the second Radio 4 (m0…) entry — same edition as items[0].
    memory.observe(items[3].pid, PROGRAMME, 840, 1680)

    const app = await buildApp({ memory })
    const body = (await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })).json()
    expect(body.episodes[3]).toMatchObject({ episode_pid: items[3].pid, last_played_at: at })
    expect(body.episodes[0].last_played_at).toBeNull()
    expect('last_played_at' in body.episodes[0]).toBe(true)
    expect(body.episodes.filter((e: any) => e.last_played_at !== null)).toHaveLength(1)

    const filtered = (
      await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes?edition_of=${items[0].pid}` })
    ).json().episodes
    expect(filtered.every((e: any) => e.episode_pid.startsWith('m0'))).toBe(true)
    const played = filtered.find((e: any) => e.episode_pid === items[3].pid)
    expect(played.last_played_at).toBe(at)
    expect(filtered[0].last_played_at).toBeNull()
    await app.close()
  })

  it('sorts by published_at descending with undated items last, feed order kept', async () => {
    const items = fixtureItems(4)
    // Scramble the feed order and strip one pubDate entirely.
    const scrambled = [items[2], items[0], items[3], items[1]]
    const rss = fixtureRss(scrambled).replace(
      `<pubDate>${items[3].pubDate}</pubDate>`,
      '',
    )
    fetchStub.mockImplementation(async () => new Response(rss, { status: 200 }))
    const app = await buildApp()
    const eps = (await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })).json().episodes
    expect(eps.map((e: any) => e.episode_pid)).toEqual([
      items[0].pid,
      items[1].pid,
      items[2].pid,
      items[3].pid, // undated — last despite sitting third in the feed
    ])
    expect(eps[3].published_at).toBeNull()
    await app.close()
  })

  it('drops items whose pid cannot be parsed', async () => {
    const rss = fixtureRss(fixtureItems(3)).replace(
      '<guid>urn:bbc:podcast:m000zz00</guid>',
      '<guid>https://example.invalid/no-pid-here-at-all/</guid>',
    )
    fetchStub.mockImplementation(async () => new Response(rss, { status: 200 }))
    const app = await buildApp()
    const body = (await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })).json()
    expect(body.episodes.map((e: any) => e.episode_pid)).toEqual(['w3ct0001', 'p000zz02'])
    await app.close()
  })

  // spec: episode-navigation/edition-filter-keeps-the-list-to-the-anchor-s-edition
  // spec: episode-navigation/the-offer-skips-heard-items-and-other-editions
  it('edition_of keeps only same-prefix items in the anchor duration band, then caps', async () => {
    const app = await buildApp()
    const res = await app.inject({
      method: 'GET',
      url: `/programmes/${PROGRAMME}/episodes?edition_of=m000zz00`,
    })
    expect(res.statusCode).toBe(200)
    const eps = res.json().episodes
    expect(eps.length).toBe(30) // 60 items, half are m0…
    expect(eps.every((e: any) => e.episode_pid.startsWith('m0'))).toBe(true)
    expect(eps.every((e: any) => e.duration_s === 1680)).toBe(true)
    await app.close()
  })

  it('caps at 50 AFTER the edition filter', async () => {
    // A feed of 120 items has 60 Radio 4 ones — the cap must bite on the
    // filtered list, not on the pre-filter 50.
    fetchStub.mockImplementation(async () => new Response(fixtureRss(fixtureItems(120)), { status: 200 }))
    const app = await buildApp()
    const eps = (
      await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes?edition_of=m000zz00` })
    ).json().episodes
    expect(eps).toHaveLength(50)
    expect(eps.every((e: any) => e.episode_pid.startsWith('m0'))).toBe(true)
    await app.close()
  })

  it('ignores an edition_of anchor that is not in the feed', async () => {
    const app = await buildApp()
    const eps = (
      await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes?edition_of=m0nothere` })
    ).json().episodes
    expect(eps).toHaveLength(50)
    expect(eps.some((e: any) => e.episode_pid.startsWith('w3ct'))).toBe(true)
    await app.close()
  })

  it('rejects a malformed programme id with 400 validation and no fetch', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/programmes/not-a-pid/episodes' })
    expect(res.statusCode).toBe(400)
    expect(res.json().error.kind).toBe('validation')
    expect(fetchStub).not.toHaveBeenCalled()
    await app.close()
  })

  // spec: episode-navigation/unknown-programme
  it('returns 404 unknown_entity for a non-catalog id without fetching the feed', async () => {
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: '/programmes/b0060000/episodes' })
    expect(res.statusCode).toBe(404)
    expect(res.json().error.kind).toBe('unknown_entity')
    expect(fetchStub).not.toHaveBeenCalled()
    await app.close()
  })

  it('maps a feed failure through the upstream_bad mapping', async () => {
    fetchStub.mockImplementation(async () => new Response('nope', { status: 403 }))
    const app = await buildApp()
    const res = await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })
    expect(res.statusCode).toBe(502)
    expect(res.json().error.kind).toBe('upstream_bad')
    await app.close()
  })

  it('serves a second request within 10 min from cache and refetches after the TTL', async () => {
    let now = 1_000_000
    configureFeedCache({ now: () => now })
    const memory = newMemory()
    const app = await buildApp({ memory })
    await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })
    expect(fetchStub).toHaveBeenCalledTimes(1)

    now += 5 * 60_000
    // A play that just finished must show through the cached feed items.
    const pid = fixtureItems()[1].pid
    memory.observe(pid, PROGRAMME, 540, 540)
    memory.markEof(pid)

    const second = await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })
    expect(fetchStub).toHaveBeenCalledTimes(1)
    expect(second.json().episodes[1]).toMatchObject({ episode_pid: pid, heard: true })

    now += 5 * 60_000 + 1_000
    await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })
    expect(fetchStub).toHaveBeenCalledTimes(2)
    await app.close()
  })
})
