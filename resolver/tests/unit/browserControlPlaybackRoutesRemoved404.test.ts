/**
 * browser-control: the browser-playback surface (/playback/play,
 * /playback/pause, /playback/stop) is gone. The real browser and playback
 * routes are registered on one app, as src/index.ts does, with a recording
 * stub page: every page call (a11y-tree lookup, click, media-element read)
 * is recorded. A /playback/* POST answers 404 and touches nothing; audio is
 * started and paused only through the mpv-backed POST /play and POST /pause
 * (real Player, fake mpv on a unix socket).
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

vi.mock('node:child_process', (orig) => import('../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

// Every property read on the stub page, in order: getByRole, locator,
// evaluate, $$eval, click, … A page interaction of any kind lands here.
const { pageCalls, getPage, getContext } = vi.hoisted(() => {
  const pageCalls: string[] = []
  const page = new Proxy({}, {
    get(_t, prop) {
      if (prop === 'then') return undefined
      pageCalls.push(String(prop))
      return () => { throw new Error(`stub page: ${String(prop)} called`) }
    },
  })
  return {
    pageCalls,
    getPage: vi.fn(async () => page),
    getContext: vi.fn(async () => { throw new Error('stub: getContext called') }),
  }
})

vi.mock('../../src/browser.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/browser.js')>()),
  getPage,
  getContext,
}))

import Fastify, { type FastifyInstance } from 'fastify'
import { fakeMpv, useFakeClock, advance, drive, flushIo } from '../support/fakeMpv.js'
import {
  initPlaybackDevice,
  initMpvIpcSocketPath,
  getState,
  startPlayback,
  stopPlayback,
  type ContentRef,
} from '../../src/playback.js'
import { registerBrowserRoutes } from '../../src/browserRoutes.js'
import { registerPlayRoute } from '../../src/playRoute.js'
import { registerStatusRoute } from '../../src/statusRoute.js'
import { __resetZoneStateForTests } from '../../src/zone.js'
import { wirePlayer, type PlayerWiring } from '../support/playerWiring.js'
import type { Resolver } from '../../src/resolver/index.js'
import type { Resolved } from '../../src/types.js'

const RESOLVED: Resolved = {
  tier: 'tier1',
  title: 'More or Less',
  stream_url: 'https://media.example.invalid/podcasts/more-or-less.mp3',
}

const PODCAST: ContentRef = {
  url: 'https://media.example.invalid/podcasts/episode-1.mp3',
  title: 'Episode 1',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
}

const resolver = {
  resolveContent: vi.fn(async () => RESOLVED),
  searchAudio: vi.fn(async () => { throw new Error('not expected') }),
} as unknown as Resolver

let app: FastifyInstance
let zoneDir: string
let wiring: PlayerWiring | null = null

function expectNoPageInteraction() {
  expect(getPage).not.toHaveBeenCalled()
  expect(getContext).not.toHaveBeenCalled()
  expect(pageCalls).toEqual([])
}

beforeAll(async () => {
  zoneDir = mkdtempSync(join(tmpdir(), 'playback-routes-removed-'))
  app = Fastify()
  registerBrowserRoutes(app, { debugRoutes: true })
  registerPlayRoute(app, { resolver })
  registerStatusRoute(app, getState)
  await app.ready()
  initPlaybackDevice(undefined)
  initMpvIpcSocketPath(fakeMpv.socketPath)
})

afterAll(async () => {
  await app.close()
  rmSync(zoneDir, { recursive: true, force: true })
})

beforeEach(async () => {
  vi.spyOn(process.stderr, 'write').mockImplementation(() => true)
  pageCalls.length = 0
  getPage.mockClear()
  getContext.mockClear()
  __resetZoneStateForTests()
  wiring = await wirePlayer({ audioOut: 'alsa', zoneStatePath: join(zoneDir, 'zone.json'), controller: null })
})

afterEach(async () => {
  wiring?.unwire()
  wiring = null
  await drive(stopPlayback())
  vi.useRealTimers()
  vi.restoreAllMocks()
  fakeMpv.reset()
  __resetZoneStateForTests()
})

describe('browser-playback routes are removed', () => {
  // spec: browser-control/play-on-a-loaded-bbc-sounds-play-page
  it('POST /playback/play on a loaded play page is a 404 with no page interaction; POST /play starts mpv', async () => {
    const res = await app.inject({ method: 'POST', url: '/playback/play' })
    expect(res.statusCode).toBe(404)
    expectNoPageInteraction()
    expect(fakeMpv.children).toHaveLength(0)

    useFakeClock()
    let done = false
    const pending = app.inject({ method: 'POST', url: '/play', payload: { kind: 'audio', name: 'More or Less' } })
      .then((r) => { done = true; return r })
    const child = await fakeMpv.waitForChild(1)
    await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
    await flushIo()
    child.play()
    while (!done) {
      child.tickPlaybackTime(1)
      await advance(100)
    }
    const played = await pending
    expect(played.statusCode).toBe(200)
    expect(played.json().state).toBe('playing')
    expect(resolver.resolveContent).toHaveBeenCalled()
    expect(child.url).toBe(RESOLVED.stream_url)
    expect(getState().state).toBe('playing')
    expectNoPageInteraction()
  })

  // spec: browser-control/play-on-a-page-with-no-playback-surface
  it('POST /playback/play on a page with no playback surface is a 404 with no page interaction', async () => {
    const res = await app.inject({ method: 'POST', url: '/playback/play', payload: {} })
    expect(res.statusCode).toBe(404)
    expectNoPageInteraction()
    expect(fakeMpv.children).toHaveLength(0)
    expect(getState().state).toBe('idle')
  })

  for (const route of ['/playback/pause', '/playback/stop']) {
    // spec: browser-control/pause-or-stop-when-no-media-element-is-present
    it(`POST ${route} with or without a media element is a 404 with no page interaction`, async () => {
      const res = await app.inject({ method: 'POST', url: route })
      expect(res.statusCode).toBe(404)
      expectNoPageInteraction()
      expect(fakeMpv.children).toHaveLength(0)
    })
  }

  // spec: browser-control/pause-while-playing
  it('POST /playback/pause while mpv is playing is a 404 and leaves mpv playing; POST /pause pauses mpv over IPC', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 0 } })
    await drive(startPlayback(PODCAST))
    await flushIo()
    expect(getState().state).toBe('playing')
    const child = fakeMpv.latest()

    const res = await drive(app.inject({ method: 'POST', url: '/playback/pause' }))
    expect(res.statusCode).toBe(404)
    expectNoPageInteraction()
    expect(child.properties.pause).not.toBe(true)
    expect(getState().state).toBe('playing')

    const paused = await drive(app.inject({ method: 'POST', url: '/pause' }))
    expect(paused.statusCode).toBe(200)
    expect(paused.json().state).toBe('paused')
    expect(child.properties.pause).toBe(true)
    expect(child.commands.some((c) => Array.isArray(c.command) && c.command[0] === 'set_property'
      && c.command[1] === 'pause' && c.command[2] === true)).toBe(true)
    expectNoPageInteraction()
  })
})

/** Start More or Less through POST /play against the fake mpv; mpv reports
 *  a 1800 s duration and playback ticking. */
async function playThroughPostPlay() {
  useFakeClock()
  let done = false
  const pending = app.inject({ method: 'POST', url: '/play', payload: { kind: 'audio', name: 'More or Less' } })
    .then((r) => { done = true; return r })
  const child = await fakeMpv.waitForChild(1)
  await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
  await flushIo()
  child.emitProperty('duration', 1800)
  child.play()
  while (!done) {
    child.tickPlaybackTime(1)
    await advance(100)
  }
  const played = await pending
  expect(played.statusCode).toBe(200)
  await flushIo()
  return child
}

describe('mpv-backed playback state and verbs', () => {
  // spec: browser-control/playback-control-not-found-on-a-page-expected-to-have-one
  it('POST /playback/play on a loaded BBC Sounds page answers 404 without looking for a play control', async () => {
    const res = await app.inject({ method: 'POST', url: '/playback/play' })
    expect(res.statusCode).toBe(404)
    expect(res.body).not.toMatch(/playback control not found/i)
    expect(res.body).not.toMatch(/snapshot|media region/i)
    expectNoPageInteraction()
    expect(pageCalls.filter((c) => /getByRole|locator|click|evaluate|accessibility|ariaSnapshot/.test(c))).toEqual([])
    expect(fakeMpv.children).toHaveLength(0)
  })

  // spec: browser-control/query-playback-state-while-playing
  it('GET /state while mpv plays POST /play content reports playing, mediaTime, duration and source; /playback/state is 404', async () => {
    await playThroughPostPlay()
    const res = await drive(app.inject({ method: 'GET', url: '/state' }))
    expect(res.statusCode).toBe(200)
    const body = res.json()
    expect(body.state).toBe('playing')
    expect(typeof body.mediaTime).toBe('number')
    expect(body.mediaTime).toBeGreaterThan(0)
    expect(body.duration).toBe(1800)
    expect(body.source).toBe('tier1')

    const legacy = await drive(app.inject({ method: 'GET', url: '/playback/state' }))
    expect(legacy.statusCode).toBe(404)
    expectNoPageInteraction()
  })

  // spec: browser-control/playback-state-has-one-canonical-source
  it('GET /state and the /status playback field report the same mpv-backed state with no page evaluate', async () => {
    await playThroughPostPlay()
    const stateRes = await drive(app.inject({ method: 'GET', url: '/state' }))
    expectNoPageInteraction()

    const page = { url: vi.fn(() => 'https://www.bbc.co.uk/sounds'), title: vi.fn(async () => 'BBC Sounds'), evaluate: vi.fn() }
    getPage.mockResolvedValueOnce(page as never)
    const statusRes = await drive(app.inject({ method: 'GET', url: '/status' }))
    expect(statusRes.statusCode).toBe(200)
    const playback = statusRes.json().playback
    const state = stateRes.json()
    expect(playback.state).toBe('playing')
    for (const key of ['state', 'mediaTime', 'duration', 'source', 'title'] as const) {
      expect(playback[key]).toEqual(state[key])
    }
    expect(playback).toEqual(getState())
    expect(page.evaluate).not.toHaveBeenCalled()
    expect(pageCalls).toEqual([])
  })

  // spec: browser-control/playback-via-the-dedicated-verbs
  it('pause, unpause and stop go through the mpv-backed verbs and return { state, title, started_at }; /playback/* is 404', async () => {
    const child = await playThroughPostPlay()
    const startedAt = getState().startedAt
    expect(startedAt).toBeTruthy()

    const expected: Array<[string, string]> = [['/pause', 'paused'], ['/unpause', 'playing'], ['/stop', 'idle']]
    for (const [url, want] of expected) {
      const res = await drive(app.inject({ method: 'POST', url }))
      expect(res.statusCode, url).toBe(200)
      const body = res.json()
      for (const key of Object.keys(body)) expect(['state', 'title', 'started_at'], url).toContain(key)
      expect(body.state, url).toBe(want)
      if (want !== 'idle') {
        expect(body.title, url).toBe('More or Less')
        expect(body.started_at, url).toBe(startedAt)
      }
    }
    const pauses = child.commands.filter((c) => Array.isArray(c.command) && c.command[0] === 'set_property' && c.command[1] === 'pause')
    expect(pauses.map((c) => c.command[2])).toEqual([true, false])

    for (const [method, url] of [['POST', '/playback/play'], ['POST', '/playback/pause'], ['POST', '/playback/stop'], ['GET', '/playback/state']] as const) {
      const res = await app.inject({ method, url })
      expect(res.statusCode, url).toBe(404)
    }
    expectNoPageInteraction()
  })
})
