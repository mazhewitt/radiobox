/**
 * browser-control: stopping. POST /playback/stop is gone (404) whatever is
 * playing (live radio, on-demand, paused, already stopped); stopping goes
 * only through the mpv-backed POST /stop. The real browser and playback
 * routes are registered on one app, as src/index.ts does, with a recording
 * stub page: every page call (a11y-tree lookup, click, media-element read)
 * is recorded (real Player, fake mpv on a unix socket).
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
  zoneDir = mkdtempSync(join(tmpdir(), 'playback-stop-removed-'))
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


const RADIO_4: ContentRef = {
  url: 'https://as-hls-ww-live.akamaized.net/pool_55057080/live/ww/bbc_radio_fourfm/bbc_radio_fourfm.isml/bbc_radio_fourfm-audio%3d96000.norewind.m3u8',
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  cookieRequired: false,
  stationId: 'bbc_radio_fourfm',
}

async function startOnMpv(ref: ContentRef) {
  useFakeClock()
  fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 0 } })
  await drive(startPlayback(ref))
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

function sentStop(child: ReturnType<typeof fakeMpv.latest>) {
  return child.commands.some((c) => Array.isArray(c.command) && (c.command[0] === 'stop' || c.command[0] === 'quit'))
}

/** POST /playback/stop: 404, no page touched, mpv left exactly as it was. */
async function expectLegacyStopIs404(child: ReturnType<typeof fakeMpv.latest> | null, stateBefore: string) {
  const res = await drive(app.inject({ method: 'POST', url: '/playback/stop' }))
  expect(res.statusCode).toBe(404)
  expectNoPageInteraction()
  expect(getState().state).toBe(stateBefore)
  if (child) {
    expect(sentStop(child)).toBe(false)
    expect(child.exited).toBe(false)
  }
}

/** POST /stop: 200, state idle, mpv stopped and terminated. */
async function expectMpvStop(child: ReturnType<typeof fakeMpv.latest> | null) {
  const res = await drive(app.inject({ method: 'POST', url: '/stop' }))
  expect(res.statusCode).toBe(200)
  expect(res.json().state).toBe('idle')
  expect(getState().state).toBe('idle')
  if (child) {
    expect(sentStop(child)).toBe(true)
    expect(child.exited).toBe(true)
  }
  expectNoPageInteraction()
}

describe('stopping: /playback/stop is gone, POST /stop stops mpv', () => {
  // spec: browser-control/stop-on-a-live-stream
  it('live radio playing: POST /playback/stop is a 404 with no page interaction; POST /stop terminates mpv and is idle', async () => {
    const child = await startOnMpv(RADIO_4)
    expect(child.url).toBe(RADIO_4.url)
    await expectLegacyStopIs404(child, 'playing')
    await expectMpvStop(child)
  })

  for (const paused of [false, true]) {
    // spec: browser-control/stop-on-on-demand-content
    // spec: browser-control/stop-when-already-paused
    it(`on-demand content ${paused ? 'paused' : 'playing'}: POST /playback/stop is a 404 with no page interaction; POST /stop terminates mpv and is idle`, async () => {
      const child = await startOnMpv(PODCAST)
      if (paused) {
        const p = await drive(app.inject({ method: 'POST', url: '/pause' }))
        expect(p.json().state).toBe('paused')
      }
      await expectLegacyStopIs404(child, paused ? 'paused' : 'playing')
      await expectMpvStop(child)
    })
  }

  // spec: browser-control/stop-when-already-paused
  it('already stopped: POST /playback/stop is a 404 with no page interaction; POST /stop answers 200 idle', async () => {
    expect(getState().state).toBe('idle')
    const spawned = fakeMpv.children.length
    await expectLegacyStopIs404(null, 'idle')
    await expectMpvStop(null)
    expect(fakeMpv.children).toHaveLength(spawned)
  })
})
