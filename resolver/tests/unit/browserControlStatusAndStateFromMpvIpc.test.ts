/**
 * browser-control: /state and the `playback` field of /status are the
 * resolver's in-memory mpv playback state, driven by mpv JSON IPC property
 * changes (real Player, fake mpv on a unix socket). The browser page is a
 * recording stub: /status may read its url and title, and nothing else.
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

vi.mock('node:child_process', (orig) => import('../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

// A recording page: every property read lands in pageCalls. url() and
// title() answer from `pageInfo`; any other page call throws.
const { pageCalls, pageInfo, getPage, getSessionInfo } = vi.hoisted(() => {
  const pageCalls: string[] = []
  const pageInfo = { url: 'https://www.bbc.co.uk/sounds', title: 'BBC Sounds' }
  const page = new Proxy({}, {
    get(_t, prop) {
      if (prop === 'then') return undefined
      pageCalls.push(String(prop))
      if (prop === 'url') return () => pageInfo.url
      if (prop === 'title') return async () => pageInfo.title
      return () => { throw new Error(`stub page: ${String(prop)} called`) }
    },
  })
  return {
    pageCalls,
    pageInfo,
    getPage: vi.fn(async () => page),
    getSessionInfo: vi.fn(() => ({ authenticated: true, email: 'user@example.com' })),
  }
})

vi.mock('../../src/browser.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/browser.js')>()),
  getPage,
}))

vi.mock('../../src/auth.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/auth.js')>()),
  getSessionInfo,
}))

import Fastify, { type FastifyInstance } from 'fastify'
import { fakeMpv, useFakeClock, advance, drive, flushIo, type FakeMpvChild } from '../support/fakeMpv.js'
import {
  initPlaybackDevice,
  initMpvIpcSocketPath,
  getState,
  startPlayback,
  stopPlayback,
  type ContentRef,
} from '../../src/playback.js'
import { registerPlayRoute } from '../../src/playRoute.js'
import { registerStatusRoute } from '../../src/statusRoute.js'
import { __resetZoneStateForTests } from '../../src/zone.js'
import { wirePlayer, type PlayerWiring } from '../support/playerWiring.js'
import type { Resolver } from '../../src/resolver/index.js'
import type { Resolved } from '../../src/types.js'

const SIX_STATES = ['playing', 'paused', 'stopped', 'loading', 'error', 'idle']
const OBSERVED = ['pause', 'idle-active', 'playback-time', 'duration', 'eof-reached', 'media-title']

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

const RADIO_4: ContentRef = {
  url: 'https://as-hls-ww-live.akamaized.net/pool_55057080/live/ww/bbc_radio_fourfm/bbc_radio_fourfm.isml/bbc_radio_fourfm-audio%3d96000.norewind.m3u8',
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  cookieRequired: false,
  stationId: 'bbc_radio_fourfm',
}

const resolver = {
  resolveContent: vi.fn(async () => RESOLVED),
  searchAudio: vi.fn(async () => { throw new Error('not expected') }),
} as unknown as Resolver

let app: FastifyInstance
let zoneDir: string
let wiring: PlayerWiring | null = null

/** Only url() and title() were read from the page: no media-element probe,
 *  no evaluate, no shadow-root walk, no a11y-tree lookup. */
function expectOnlyUrlAndTitleRead() {
  for (const call of pageCalls) expect(['url', 'title']).toContain(call)
}

async function getJson(url: string) {
  const res = await drive(app.inject({ method: 'GET', url }))
  return { status: res.statusCode, body: res.json() }
}

/** Spawn mpv through startPlayback without autoPlay: it stays `loading`
 *  until the test makes mpv report idle-active=false. */
async function spawnLoading(ref: ContentRef): Promise<FakeMpvChild> {
  const started = startPlayback(ref)
  const child = await fakeMpv.waitForChild(fakeMpv.children.length + 1)
  await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
  await flushIo()
  void started.catch(() => {})
  return child
}

beforeAll(async () => {
  zoneDir = mkdtempSync(join(tmpdir(), 'status-state-mpv-ipc-'))
  app = Fastify()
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
  pageInfo.url = 'https://www.bbc.co.uk/sounds'
  pageInfo.title = 'BBC Sounds'
  getPage.mockClear()
  getSessionInfo.mockClear()
  __resetZoneStateForTests()
  wiring = await wirePlayer({ audioOut: 'alsa', zoneStatePath: join(zoneDir, 'zone.json'), controller: null })
  useFakeClock()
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

describe('browser-control /status playback is the mpv state', () => {
  // spec: browser-control/status-with-active-playback
  it('GET /status while mpv plays POST /play content carries the /state playback fields beside unchanged session and page', async () => {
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
    expect((await pending).statusCode).toBe(200)
    await flushIo()

    const state = await getJson('/state')
    const status = await getJson('/status')
    expect(status.status).toBe(200)
    const playback = status.body.playback
    expect(playback.state).toBe('playing')
    for (const key of ['state', 'mediaTime', 'duration', 'source', 'title'] as const) {
      expect(playback[key], key).toEqual(state.body[key])
    }
    expect(playback.source).toBe('tier1')
    expect(playback.title).toBe('More or Less')
    expect(playback.duration).toBe(1800)
    expect(status.body.session).toEqual({ authenticated: true, email: 'user@example.com' })
    expect(status.body.page).toEqual({ url: 'https://www.bbc.co.uk/sounds', title: 'BBC Sounds' })
    expectOnlyUrlAndTitleRead()
  })

  // spec: browser-control/status-with-authenticated-session-and-active-playback
  it('GET /status with an authenticated session on the Radio 4 play page reports mpv playing Radio 4 through Tier 2', async () => {
    pageInfo.url = 'https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm'
    pageInfo.title = 'BBC Radio 4 FM'
    const child = await spawnLoading(RADIO_4)
    child.play()
    child.emitProperty('duration', null)
    child.emitProperty('playback-time', 120.5)
    await flushIo()

    const status = await getJson('/status')
    expect(status.status).toBe(200)
    expect(status.body).toMatchObject({
      session: { authenticated: true, email: 'user@example.com' },
      page: { url: 'https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm', title: 'BBC Radio 4 FM' },
      playback: { state: 'playing', mediaTime: 120.5, duration: null, source: 'tier2' },
    })
    expect(['tier1', 'tier2', 'tier3']).toContain(status.body.playback.source)
    expect(status.body.playback.source).not.toMatch(/^https?:/)
    expect(status.body.playback).toEqual(JSON.parse(JSON.stringify(getState())))
    expectOnlyUrlAndTitleRead()
  })

  // spec: browser-control/status-reports-mpv-playback-state-without-probing-the-page
  it('GET /status copies the in-memory mpv state without probing the page, and reports an mpv error as error', async () => {
    const child = await spawnLoading(PODCAST)
    child.play()
    child.tickPlaybackTime(42)
    await flushIo()

    const playing = await getJson('/status')
    expect(playing.status).toBe(200)
    expect(playing.body.playback).toEqual(JSON.parse(JSON.stringify(getState())))
    expect(playing.body.playback.state).toBe('playing')
    expect(playing.body.playback.mediaTime).toBe(42)
    expectOnlyUrlAndTitleRead()

    // The page's own playback would read idle: /status must not ask it.
    child.exit(1)
    await flushIo()
    const failed = await getJson('/status')
    expect(failed.status).toBe(200)
    expect(failed.body.playback.state).toBe('error')
    expect(typeof failed.body.playback.error.code).toBe('number')
    expect(failed.body.playback.error.message).toMatch(/mpv exited unexpectedly/)
    expect(failed.body.playback).toEqual(JSON.parse(JSON.stringify(getState())))
    expectOnlyUrlAndTitleRead()
  })
})

describe('browser-control /state is tracked from mpv IPC events', () => {
  // spec: browser-control/state-derivation-uses-mpv-ipc-events
  it('the resolver observes the six mpv properties and derives state, title, mediaTime and duration from their changes', async () => {
    const child = await spawnLoading(PODCAST)
    const observed = child.commands
      .filter((c) => Array.isArray(c.command) && c.command[0] === 'observe_property')
      .map((c) => c.command[2])
    expect([...observed].sort()).toEqual([...OBSERVED].sort())
    expect(getState().state).toBe('loading')

    child.emitProperty('media-title', 'More or Less: Pandemic numbers')
    child.emitProperty('duration', 1800)
    child.play() // idle-active=false
    child.emitProperty('playback-time', 61)
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', title: 'More or Less: Pandemic numbers', duration: 1800, mediaTime: 61 })

    child.emitProperty('pause', true)
    await flushIo()
    expect(getState().state).toBe('paused')
    child.emitProperty('pause', false)
    await flushIo()
    expect(getState().state).toBe('playing')

    child.emitProperty('eof-reached', true)
    await flushIo()
    expect(getState().state).toBe('stopped')

    await drive(stopPlayback())
    const second = await spawnLoading(PODCAST)
    second.play()
    await flushIo()
    expect(getState().state).toBe('playing')
    second.emitProperty('idle-active', true)
    await flushIo()
    expect(getState().state).toBe('stopped')

    expect(getPage).not.toHaveBeenCalled()
    expect(pageCalls).toEqual([])
  })

  // spec: browser-control/state-shape-enumerates-six-values
  it('GET /state reports only the six values: idle, loading, playing, paused, stopped at end of content, error with detail, idle after POST /stop', async () => {
    const seen: string[] = []
    const read = async () => {
      const res = await getJson('/state')
      expect(res.status).toBe(200)
      expect(SIX_STATES).toContain(res.body.state)
      seen.push(res.body.state)
      return res.body
    }

    expect((await read()).state).toBe('idle')
    const child = await spawnLoading(PODCAST)
    expect((await read()).state).toBe('loading')
    child.play()
    await flushIo()
    expect((await read()).state).toBe('playing')
    child.emitProperty('pause', true)
    await flushIo()
    expect((await read()).state).toBe('paused')
    child.emitProperty('pause', false)
    child.emitProperty('eof-reached', true)
    await flushIo()
    expect((await read()).state).toBe('stopped')

    await drive(stopPlayback())
    const second = await spawnLoading(PODCAST)
    second.play()
    await flushIo()
    second.exit(1)
    await flushIo()
    const failed = await read()
    expect(failed.state).toBe('error')
    expect(failed.error).toMatchObject({ code: expect.any(Number), message: expect.stringMatching(/mpv exited/) })

    const third = await spawnLoading(PODCAST)
    third.play()
    await flushIo()
    expect((await read()).state).toBe('playing')
    const stopped = await drive(app.inject({ method: 'POST', url: '/stop' }))
    expect(stopped.statusCode).toBe(200)
    expect((await read()).state).toBe('idle')

    expect(seen).toEqual(['idle', 'loading', 'playing', 'paused', 'stopped', 'error', 'playing', 'idle'])
    expect(getPage).not.toHaveBeenCalled()
    expect(pageCalls).toEqual([])
  })
})
