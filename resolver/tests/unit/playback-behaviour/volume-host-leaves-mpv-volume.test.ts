/**
 * playback: POST /volume/host is the host ALSA knob, separate from mpv's own
 * per-instance `volume` property (the duck/restore knob). While BBC content
 * plays with mpv at volume 70, a `{ delta_percent: -10 }` drops the zone's
 * mixer by 10 and leaves mpv's volume at 70.
 *
 * Public surface only: the volume routes and the Player's exported functions,
 * against the fake mpv (a real unix-socket IPC server), so ANY mpv volume
 * write the route made would reach the fake and show up both in its property
 * table and in the commands it received. `amixer` is the only faked shell-out:
 * a scripted mixer whose level the test reads back. The zone is the default
 * (no zone set), which routes to amixer.
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

const mixer = vi.hoisted(() => {
  const state = { level: 0, commands: [] as string[] }
  // A scripted `amixer`: `sget` reports the level, `sset N%-` / `N%+` / `N%`
  // moves it, and both print the level as amixer does.
  function exec(cmd: string, cb: (err: Error | null, stdout: string, stderr: string) => void): unknown {
    state.commands.push(cmd)
    const set = cmd.match(/ sset \S+ (\d+)%([+-]?) /)
    if (set) {
      const n = Number(set[1])
      const next = set[2] === '-' ? state.level - n : set[2] === '+' ? state.level + n : n
      state.level = Math.min(100, Math.max(0, next))
    } else if (!/ sget /.test(cmd)) {
      setImmediate(() => cb(new Error(`unexpected exec: ${cmd}`), '', ''))
      return {}
    }
    const out = `  Mono: Playback ${Math.round((state.level / 100) * 65536)} [${state.level}%] [on]\n`
    setImmediate(() => cb(null, out, ''))
    return {}
  }
  return { state, exec }
})

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig, { exec: mixer.exec })))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import Fastify, { type FastifyInstance } from 'fastify'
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
import { getMpvProperty } from '../../../src/mpvIpc.js'
import { registerVolumeRoutes } from '../../../src/volumeRoutes.js'

const RADIO_4: ContentRef = {
  url: 'https://live.example.invalid/bbc_radio_fourfm/master.m3u8',
  title: 'Radio 4',
  source: 'tier2',
  tier: 'tier2',
  cookieRequired: false,
  stationId: 'bbc_radio_fourfm',
}

let app: FastifyInstance

/** Every command mpv received that could change its volume. */
function volumeWrites(child: FakeMpvChild): unknown[][] {
  const named = ['set_property', 'add', 'cycle', 'multiply', 'set', 'af', 'af-command']
    .flatMap((name) => child.sent(name))
  return named.filter((c) => c[0] === 'af' || c[0] === 'af-command' || String(c[1]).includes('volume'))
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
  mixer.state.level = 0
  mixer.state.commands.length = 0
})

afterEach(async () => {
  await drive(stopPlayback())
  await drive(restorePlayback())
  vi.useRealTimers()
  vi.restoreAllMocks()
  fakeMpv.reset()
})

describe('POST /volume/host while BBC content is playing', () => {
  // spec: playback/post-volume-host-does-not-modify-mpv-volume
  it('delta_percent -10 drops the zone volume by 10 and mpv volume property stays at 70', async () => {
    useFakeClock()
    mixer.state.level = 70
    fakeMpv.defaults({ autoPlay: true, properties: { volume: 70 } })
    await drive(startPlayback(RADIO_4))
    await flushIo()
    const child = fakeMpv.latest()
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4', source: 'tier2' })
    expect(await drive(getMpvProperty<number>('volume'))).toBe(70)
    const writesBefore = volumeWrites(child).length

    const res = await drive(app.inject({ method: 'POST', url: '/volume/host', payload: { delta_percent: -10 } }))
    await flushIo()

    // The active zone's volume drops by 10.
    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ volume_percent: 60, clamped: false })
    expect(mixer.state.level).toBe(60)
    expect(mixer.state.commands.filter((c) => c.includes(' sset '))).toEqual([
      expect.stringMatching(/^amixer .* sset Master 10%- unmute$/),
    ])

    // mpv's `volume` property is still 70: read back over the IPC socket, in
    // the fake's property table, and no volume write reached mpv.
    expect(await drive(getMpvProperty<number>('volume'))).toBe(70)
    expect(child.properties.volume).toBe(70)
    expect(volumeWrites(child).length).toBe(writesBefore)
    expect(fakeMpv.children).toHaveLength(1)
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })
  })
})
