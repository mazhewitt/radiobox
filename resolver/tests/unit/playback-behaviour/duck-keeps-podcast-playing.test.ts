/**
 * audio-duck-on-wake: a timer chime over a Tier 1 podcast on the kitchen zone.
 * The chime's `/volume/duck` attenuates the podcast exactly as it would live
 * radio: the same mpv keeps playing, quieter, with no pause, seek, reload or
 * respawn, so its position is untouched; the chime's `/volume/restore` brings
 * it back to the original volume. The orchestrator half (a timer fire sends
 * duck, holds for the chime, then restores) is
 * crates/radiobox-orchestrator/tests/audio_duck_on_wake_podcast_chime.rs.
 *
 * Public surface only: the Player's exported functions and the volume routes,
 * against the fake mpv. Audio-out `alsa` with no zone wiring: content is on
 * the default `kitchen` zone, where a duck applies.
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  restorePlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerVolumeRoutes } from '../../../src/volumeRoutes.js'

const PODCAST: ContentRef = {
  url: 'https://media.example.invalid/podcasts/episode-1.mp3',
  title: 'Episode 1',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
  programmeId: 'b006qshd',
  episodePid: 'p0episode1',
}

let app: FastifyInstance

async function post(url: string, payload?: Record<string, unknown>) {
  const res = await drive(app.inject({ method: 'POST', url, ...(payload === undefined ? {} : { payload }) }))
  return { status: res.statusCode, body: res.json() }
}

/** Every command that moves, reloads or stops playback, as mpv received it. */
function positionMoving(child: FakeMpvChild): unknown[][] {
  const named = ['seek', 'loadfile', 'stop', 'playlist-play-index', 'revert-seek']
    .flatMap((name) => child.sent(name))
  const setPos = child.sent('set_property')
    .filter((c) => ['time-pos', 'playback-time', 'percent-pos', 'pause'].includes(c[1] as string))
  return [...named, ...setPos]
}

beforeAll(async () => {
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
  app = Fastify()
  registerVolumeRoutes(app)
  await app.ready()
})

afterAll(async () => {
  await app.close()
})

beforeEach(() => {
  vi.spyOn(process.stderr, 'write').mockImplementation(() => true)
})

afterEach(async () => {
  await drive(stopPlayback())
  await drive(restorePlayback())
  vi.useRealTimers()
  vi.restoreAllMocks()
  fakeMpv.reset()
})

describe('a timer chime over a Tier 1 podcast', () => {
  // spec: audio-duck-on-wake/chime-fires-while-a-podcast-is-playing
  it('ducks the podcast like live radio: it keeps playing quieter, its position untouched, then the volume is restored', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 0 } })
    await drive(startPlayback(PODCAST))
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', source: 'tier1', title: 'Episode 1', episodePid: 'p0episode1' })
    const child = fakeMpv.latest()
    child.tickPlaybackTime(754)
    await flushIo()

    // The chime's duck: -20 dB, 100 -> 10, the same answer as for live radio.
    expect(await post('/volume/duck', { delta_db: 20 })).toEqual({
      status: 200,
      body: { ducked: true, previous_volume_percent: 100, current_volume_percent: 10, delta_db: 20 },
    })
    expect(child.properties.volume).toBe(10)
    expect(child.properties.pause).toBe(false)
    expect(child.properties['time-pos']).toBe(754)

    // During the chime the podcast keeps playing at the reduced volume.
    child.tickPlaybackTime(3)
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', title: 'Episode 1' })
    expect(child.properties['time-pos']).toBe(757)
    expect(child.properties.volume).toBe(10)

    // The chime ends: the original volume comes back on the same mpv.
    expect(await post('/volume/restore')).toEqual({ status: 200, body: { restored: true, current_volume_percent: 100 } })
    expect(child.properties.volume).toBe(100)
    expect(child.sent('set_property').filter((c) => c[1] === 'volume').map((c) => c[2])).toEqual([10, 100])

    // Position unaffected by the chime: one mpv throughout, never paused,
    // sought, reloaded, stopped or signalled.
    expect(child.properties['time-pos']).toBe(757)
    expect(fakeMpv.children).toHaveLength(1)
    expect(fakeMpv.latest()).toBe(child)
    expect(child.signals).toEqual([])
    expect(positionMoving(child)).toEqual([])
    expect(getState()).toMatchObject({ state: 'playing', title: 'Episode 1' })
  })
})
