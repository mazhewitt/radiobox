/**
 * episode-navigation: a brief listen leaves no resume point, and the
 * relative-stepping cursor (`last_played_at`) survives a resolver restart
 * because it is read back from the persisted memory file.
 */
import Fastify from 'fastify'
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { registerProgrammesRoute } from '../../src/programmesRoute.js'
import { resetFeedCacheForTests } from '../../src/tiers/tier1Rss.js'
import { EpisodeMemory } from '../../src/episodeMemory.js'
import { fixtureItems, fixtureRss } from './fixtures/moreOrLessFeed.js'

const PROGRAMME = 'b006qshd'

const memoryPath = () => join(mkdtempSync(join(tmpdir(), 'episode-memory-')), 'episode-memory.json')

let fetchStub: ReturnType<typeof vi.spyOn>

beforeEach(() => {
  resetFeedCacheForTests()
  fetchStub = vi
    .spyOn(global, 'fetch')
    .mockImplementation(async () => new Response(fixtureRss(), { status: 200 }))
})

afterEach(() => {
  fetchStub.mockRestore()
  resetFeedCacheForTests()
})

describe('episode-navigation brief listen', () => {
  // spec: episode-navigation/a-brief-listen-does-not-create-a-resume-point
  it('stopping an episode 90 s in records heard false and no resume_from_s', () => {
    const path = memoryPath()
    const m = new EpisodeMemory(path)
    m.load()
    m.observe('m0016abc', PROGRAMME, 90, 1680)
    m.save() // stop is a durable moment
    expect(m.flags('m0016abc')).toMatchObject({ heard: false, resume_from_s: null })

    const reloaded = new EpisodeMemory(path)
    reloaded.load()
    expect(reloaded.flags('m0016abc')).toMatchObject({ heard: false, resume_from_s: null })
  })
})

describe('episode-navigation cursor across a resolver restart', () => {
  // spec: episode-navigation/the-cursor-survives-a-resolver-restart
  it('the listing after a restart carries the persisted last_played_at of each played episode', async () => {
    const items = fixtureItems()
    const path = memoryPath()
    let clock = new Date('2026-09-10T08:00:00.000Z')
    const before = new EpisodeMemory(path, undefined, () => clock)
    before.load()
    before.observe(items[0].pid, PROGRAMME, 300, 1680)
    clock = new Date('2026-09-11T09:30:00.000Z')
    // An older episode played most recently: it, not the newest, is the cursor.
    before.observe(items[3].pid, PROGRAMME, 600, 1680)
    before.save()

    // Restart: a fresh store reads the file; nothing carries over in RAM.
    const after = new EpisodeMemory(path, undefined, () => new Date('2026-09-12T00:00:00.000Z'))
    after.load()
    const app = Fastify()
    registerProgrammesRoute(app, { memory: after, catalog: { has: (pid: string) => pid === PROGRAMME } })
    await app.ready()
    const res = await app.inject({ method: 'GET', url: `/programmes/${PROGRAMME}/episodes` })
    await app.close()
    expect(res.statusCode).toBe(200)
    const episodes = res.json().episodes as Array<{ episode_pid: string; last_played_at: string | null }>

    // The listing carries exactly the persisted timestamps and nothing else.
    // Which entry is the cursor, and the step taken from it, is the
    // orchestrator's cursor_for: proven over this same listing shape in
    // crates/radiobox-orchestrator/tests/episode_navigation_previous_after_resolver_restart.rs.
    const played = episodes
      .filter((e) => e.last_played_at !== null)
      .map((e) => [e.episode_pid, e.last_played_at])
    expect(played).toEqual([
      [items[0].pid, '2026-09-10T08:00:00.000Z'],
      [items[3].pid, '2026-09-11T09:30:00.000Z'],
    ])
  })
})
