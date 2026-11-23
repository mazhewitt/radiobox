/**
 * speaker-zones: newly started content opens on the selected zone.
 *
 * Drives POST /play end to end (real route, real Player, fake mpv on a unix
 * socket) on the PipeWire output with a fake controller: the active zone is
 * living_room and nothing is playing, the user starts BBC Radio 4, and mpv is
 * spawned pinned to the living_room sink from the first sample.
 */
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

vi.mock('node:child_process', (orig) => import('../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import Fastify, { type FastifyInstance } from 'fastify'
import { fakeMpv, useFakeClock, advance, drive, flushIo } from '../support/fakeMpv.js'
import {
  initPlaybackDevice,
  initMpvIpcSocketPath,
  getState,
  stopPlayback,
} from '../../src/playback.js'
import { registerPlayRoute } from '../../src/playRoute.js'
import { getZoneInfo, setZone, __resetZoneStateForTests, type PipeWireController } from '../../src/zone.js'
import { wirePlayer, type PlayerWiring } from '../support/playerWiring.js'
import type { Resolver } from '../../src/resolver/index.js'
import type { Resolved } from '../../src/types.js'

const RADIO_4_URL = 'https://as-hls-uk-live.akamaized.net/pool_904/live/uk/bbc_radio_fourfm/bbc_radio_fourfm.isml/bbc_radio_fourfm-audio%3d96000.norewind.m3u8'

const RESOLVED: Resolved = {
  tier: 'tier1',
  title: 'BBC Radio 4',
  stream_url: RADIO_4_URL,
}

const resolver = {
  resolveContent: vi.fn(async () => RESOLVED),
  searchAudio: vi.fn(async () => { throw new Error('not expected') }),
} as unknown as Resolver

function controller(): PipeWireController {
  return {
    listAvailableZones: vi.fn(async () => ['kitchen', 'living_room']),
    isZoneReachable: vi.fn(async () => true),
  }
}

let app: FastifyInstance
let zoneDir: string
let wiring: PlayerWiring | null = null

beforeAll(() => {
  zoneDir = mkdtempSync(join(tmpdir(), 'zone-fresh-play-'))
  app = Fastify()
  registerPlayRoute(app, { resolver })
  initPlaybackDevice(undefined)
  initMpvIpcSocketPath(fakeMpv.socketPath)
})

afterAll(() => {
  rmSync(zoneDir, { recursive: true, force: true })
})

afterEach(async () => {
  wiring?.unwire()
  wiring = null
  await drive(stopPlayback())
  vi.useRealTimers()
  fakeMpv.reset()
  __resetZoneStateForTests()
})

describe('speaker-zones: fresh play lands on the active zone', () => {
  // spec: speaker-zones/newly-started-content-opens-on-the-selected-zone
  it('with living_room active and nothing playing, starting Radio 4 spawns mpv on the living_room sink', async () => {
    __resetZoneStateForTests()
    wiring = await wirePlayer({
      audioOut: 'pipewire',
      zoneStatePath: join(zoneDir, 'zone.json'),
      controller: controller(),
      airplaySession: async () => {},
      livingRoomMonitorIntervalMs: 3_600_000,
    })
    expect((await setZone('living_room')).ok).toBe(true)

    // WHEN: the active zone is living_room and nothing is playing.
    expect(getZoneInfo().zone).toBe('living_room')
    expect(getState().state).toBe('idle')
    expect(fakeMpv.children).toHaveLength(0)

    useFakeClock()
    // AND: the user starts BBC Radio 4.
    let done = false
    const pending = app.inject({ method: 'POST', url: '/play', payload: { kind: 'live_radio', name: 'Radio 4' } })
      .then((r) => { done = true; return r })
    const child = await fakeMpv.waitForChild(1)
    await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
    await flushIo()
    child.play()
    while (!done) {
      child.tickPlaybackTime(1)
      await advance(100)
    }
    expect((await pending).statusCode).toBe(200)

    // THEN: playback begins on the living_room (Onkyo) sink.
    expect(child.url).toBe(RADIO_4_URL)
    expect(child.args).toContain('--ao=pipewire')
    expect(child.args).toContain('--audio-device=pipewire/living_room')
    expect(child.args.filter((a) => a.startsWith('--audio-device='))).toEqual(['--audio-device=pipewire/living_room'])
    expect(getState().state).toBe('playing')
    expect(getZoneInfo().zone).toBe('living_room')
  })
})
