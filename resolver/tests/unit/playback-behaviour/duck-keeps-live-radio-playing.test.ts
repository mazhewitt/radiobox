/**
 * audio-duck-on-wake: a timer chime over live BBC Radio 4 on the kitchen zone.
 * The chime's `/volume/duck` attenuates the live stream by 20 dB: the same mpv
 * keeps playing, quieter, with no pause, seek, reload or respawn, so the live
 * position is untouched; the chime's `/volume/restore` brings back the
 * original volume. The orchestrator half (a timer fire sends duck, rings the
 * chime on the satellite, then restores) is
 * crates/radiobox-orchestrator/tests/audio_duck_on_wake_chime_zones.rs.
 *
 * Public surface only: the HTTP routes registerPlayRoute registers (state,
 * volume, zone), the Player's exported functions and the zone wiring index.ts
 * does (tests/support/playerWiring.ts), against the fake mpv. A fake PipeWire
 * controller lets the zone be set to `kitchen` explicitly; on audio-out `alsa`
 * the zone switch does not respawn mpv.
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import Fastify, { type FastifyInstance } from 'fastify'
import { fakeMpv, useFakeClock, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initPlaybackDevice,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  restorePlayback,
  type ContentRef,
} from '../../../src/playback.js'
import { registerPlayRoute } from '../../../src/playRoute.js'
import { wirePlayer, type PlayerWiring } from '../../support/playerWiring.js'
import type { Resolver } from '../../../src/resolver/index.js'

const RADIO_4: ContentRef = {
  url: 'https://live.example.invalid/bbc_radio_fourfm/master.m3u8',
  title: 'Radio 4',
  source: 'tier2',
  tier: 'tier2',
  cookieRequired: false,
  stationId: 'bbc_radio_fourfm',
}

const resolver = {
  resolveContent: vi.fn(async () => { throw new Error('live-radio duck test: resolveContent not expected') }),
  searchAudio: vi.fn(async () => { throw new Error('live-radio duck test: searchAudio not expected') }),
} as unknown as Resolver

let app: FastifyInstance
let zoneDir: string
let wiring: PlayerWiring | null = null

async function post(url: string, payload?: Record<string, unknown>) {
  const res = await drive(app.inject({ method: 'POST', url, ...(payload === undefined ? {} : { payload }) }))
  return { status: res.statusCode, body: res.json() }
}

async function state(): Promise<Record<string, unknown>> {
  const res = await drive(app.inject({ method: 'GET', url: '/state' }))
  expect(res.statusCode).toBe(200)
  return res.json()
}

/** Every command that pauses, moves, reloads or stops playback, as mpv received it. */
function positionMoving(child: FakeMpvChild): unknown[][] {
  const named = ['seek', 'loadfile', 'stop', 'playlist-play-index', 'revert-seek', 'cycle']
    .flatMap((name) => child.sent(name))
  const setPos = child.sent('set_property')
    .filter((c) => ['time-pos', 'playback-time', 'percent-pos', 'pause'].includes(c[1] as string))
  return [...named, ...setPos]
}

beforeAll(() => {
  zoneDir = mkdtempSync(join(tmpdir(), 'duck-live-zone-'))
  app = Fastify()
  registerPlayRoute(app, { resolver })
  // registerPlayRoute initialises audio-out from the environment; pin it here.
  initAudioOut('alsa')
  initPlaybackDevice(undefined)
  initMpvIpcSocketPath(fakeMpv.socketPath)
})

afterAll(async () => {
  await app.close()
  rmSync(zoneDir, { recursive: true, force: true })
})

beforeEach(async () => {
  vi.spyOn(process.stderr, 'write').mockImplementation(() => true)
  wiring = await wirePlayer({
    audioOut: 'alsa',
    zoneStatePath: join(zoneDir, 'zone.json'),
    controller: {
      listAvailableZones: async () => ['kitchen', 'living_room'],
      isZoneReachable: async () => true,
    },
    airplaySession: async () => {},
  })
})

afterEach(async () => {
  wiring?.unwire()
  wiring = null
  await drive(stopPlayback())
  await drive(restorePlayback())
  vi.useRealTimers()
  vi.restoreAllMocks()
  fakeMpv.reset()
  initAudioOut('alsa')
})

describe('a timer chime over live BBC Radio 4 in the kitchen', () => {
  // spec: audio-duck-on-wake/chime-fires-while-live-radio-is-playing
  it('attenuates live radio by 20 dB without pausing it, its position untouched, then restores the original volume', async () => {
    useFakeClock()
    expect((await post('/output/zone', { zone: 'kitchen' })).body).toEqual({ ok: true, zone: 'kitchen' })
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 0 } })
    await drive(startPlayback(RADIO_4))
    await flushIo()
    const child = fakeMpv.latest()
    child.tickPlaybackTime(120)
    await flushIo()
    expect(await state()).toMatchObject({ state: 'playing', source: 'tier2', title: 'Radio 4', stationId: 'bbc_radio_fourfm' })

    // The chime's duck: -20 dB, 100 -> 10.
    expect(await post('/volume/duck', { delta_db: 20 })).toEqual({
      status: 200,
      body: { ducked: true, previous_volume_percent: 100, current_volume_percent: 10, delta_db: 20 },
    })
    expect(child.properties.volume).toBe(10)
    expect(child.properties.pause).toBe(false)
    expect(child.properties['time-pos']).toBe(120)

    // During the chime the live stream keeps playing at the reduced volume.
    child.tickPlaybackTime(3)
    await flushIo()
    expect(await state()).toMatchObject({ state: 'playing', title: 'Radio 4' })
    expect(child.properties['time-pos']).toBe(123)
    expect(child.properties.volume).toBe(10)

    // The chime ends: the original volume comes back on the same mpv.
    expect(await post('/volume/restore')).toEqual({ status: 200, body: { restored: true, current_volume_percent: 100 } })
    expect(child.properties.volume).toBe(100)
    expect(child.sent('set_property').filter((c) => c[1] === 'volume').map((c) => c[2])).toEqual([10, 100])

    // mpv is never paused and the position is unaffected: one mpv throughout,
    // never paused, sought, reloaded, stopped or signalled.
    expect(child.properties['time-pos']).toBe(123)
    expect(fakeMpv.children).toHaveLength(1)
    expect(fakeMpv.latest()).toBe(child)
    expect(child.signals).toEqual([])
    expect(positionMoving(child)).toEqual([])
    expect(await state()).toMatchObject({ state: 'playing', title: 'Radio 4' })
  })
})
