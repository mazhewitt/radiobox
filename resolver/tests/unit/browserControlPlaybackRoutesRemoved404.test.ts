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

  it('POST /playback/play on a page with no playback surface is a 404 with no page interaction', async () => {
    const res = await app.inject({ method: 'POST', url: '/playback/play', payload: {} })
    expect(res.statusCode).toBe(404)
    expectNoPageInteraction()
    expect(fakeMpv.children).toHaveLength(0)
    expect(getState().state).toBe('idle')
  })

  for (const route of ['/playback/pause', '/playback/stop']) {
    it(`POST ${route} with or without a media element is a 404 with no page interaction`, async () => {
      const res = await app.inject({ method: 'POST', url: route })
      expect(res.statusCode).toBe(404)
      expectNoPageInteraction()
      expect(fakeMpv.children).toHaveLength(0)
    })
  }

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
