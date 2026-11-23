/**
 * audio-duck-on-wake: pausing a Tier 1 podcast for a wake listen window keeps
 * its playback position for the unpause. Public surface only (Player exports)
 * against the fake mpv: the same mpv process is paused and unpaused in place,
 * with no seek, reload or respawn, so its time-pos is where it was.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, drive, flushIo } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  pausePlayback,
  unpausePlayback,
  restorePlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'

const PODCAST: ContentRef = {
  url: 'https://media.example.invalid/podcasts/episode-1.mp3',
  title: 'Episode 1',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
  programmeId: 'b006qshd',
  episodePid: 'p0episode1',
}

beforeAll(() => {
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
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

describe('pause of a Tier 1 podcast keeps its playback position', () => {
  // spec: audio-duck-on-wake/unpause-after-non-playback-control-commands
  // spec: audio-duck-on-wake/pause-preserves-podcast-playback-position
  it('mpv pauses at the current position and the unpause resumes the same mpv from it', async () => {
    useFakeClock()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 0 } })
    await drive(startPlayback(PODCAST))
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing' })
    const child = fakeMpv.latest()

    child.tickPlaybackTime(754)
    expect(child.properties['time-pos']).toBe(754)

    // Wake detection triggers pause: mpv pauses where it is.
    await expect(drive(pausePlayback())).resolves.toMatchObject({ state: 'paused', title: 'Episode 1' })
    expect(child.properties.pause).toBe(true)
    expect(child.properties['time-pos']).toBe(754)
    expect(fakeMpv.latest()).toBe(child)
    expect(child.signals).toEqual([])

    // The position survives for the subsequent unpause: same mpv, no seek,
    // reload or respawn, so playback continues from 754.
    await expect(drive(unpausePlayback())).resolves.toMatchObject({ state: 'playing', title: 'Episode 1' })
    expect(child.properties.pause).toBe(false)
    expect(child.properties['time-pos']).toBe(754)
    expect(fakeMpv.children).toHaveLength(1)
    expect(fakeMpv.latest()).toBe(child)
    expect(child.signals).toEqual([])
    const positionMoving = ['seek', 'loadfile', 'stop', 'playlist-play-index']
    for (const name of positionMoving) expect(child.commandsNamed(name)).toEqual([])
    expect(child.commands.filter((c) => Array.isArray(c.command) && c.command[0] === 'set_property'
      && c.command[1] === 'time-pos')).toEqual([])
  })
})
