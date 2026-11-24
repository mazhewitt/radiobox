/**
 * POST /seek on the resolver for three playback scenarios: relative_on_demand
 * clamping at the end and at the beginning of an episode, and a
 * relative_back_from_live rewind while mpv is already on the shim URL (a pure
 * IPC seek bounded by time-pos, not by the RAM-cache seekable-ranges).
 * registerSeekRoute + Fastify inject against a fake mpv serving real IPC on a
 * unix socket (tests/support/fakeMpv.ts).
 */
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerSeekRoute } from '../../../src/seekRoute.js'

const STATION = 'bbc_radio_fourfm'
const UK_BASE = (process.env.RADIOBOX_LIVE_HLS_BASE_URL
  ?? process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks').replace(/\/$/, '')
const MASTER_URL = `${UK_BASE}/${STATION}.m3u8`

const LIVE: ContentRef = {
  url: MASTER_URL,
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  cookieRequired: false,
  stationId: STATION,
}

const EPISODE: ContentRef = {
  url: 'https://media.example.invalid/podcasts/episode-1.mp3',
  title: 'Episode 1',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
}

/** The shim snapshot: about six hours of live history. */
const SHIM_DURATION_S = 21_600

const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

let app: FastifyInstance

function seek(body: Record<string, unknown>) {
  return drive(app.inject({ method: 'POST', url: '/seek', payload: body }))
}

/** Play `ref` and wait until the Player reports `playing`. */
async function playing(ref: ContentRef): Promise<FakeMpvChild> {
  await drive(startPlayback(ref))
  const child = fakeMpv.latest()
  await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
  await flushIo()
  expect(getState().state).toBe('playing')
  return child
}

beforeAll(async () => {
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
  app = Fastify()
  registerSeekRoute(app)
  await app.ready()
})

afterAll(async () => {
  await app.close()
})

afterEach(async () => {
  await drive(stopPlayback())
  vi.useRealTimers()
  vi.unstubAllGlobals()
  fakeMpv.reset()
})

/** Fake clock, autoplaying mpv, and no real network for the shim's HEAD probe. */
function setup(): void {
  useFakeClock()
  vi.stubGlobal('fetch', vi.fn(async () => new Response(null, { status: 200 })))
  fakeMpv.defaults({ autoPlay: true })
}

describe('relative_on_demand clamps', () => {
  // spec: playback/post-seek-with-relative-on-demand-clamps-at-end-and-signals-clamped-end
  it('+120 on an 1800 s episode at 1750: seek 1798 absolute, position_s 1798, clamped end', async () => {
    setup()
    const child = await playing(EPISODE)
    child.setProperty('time-pos', 1750)
    child.setProperty('duration', 1800)

    const res = await seek({ mode: 'relative_on_demand', delta_s: 120 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, position_s: 1798, clamped: 'end' })
    expect(child.sent('seek')).toEqual([['seek', 1798, 'absolute']])
    expect(fakeMpv.children).toHaveLength(1)
  })

  // spec: playback/post-seek-with-relative-on-demand-clamps-at-begin-and-signals-clamped-begin
  it('-300 on an episode at 60: seek 0 absolute, position_s 0, clamped begin', async () => {
    setup()
    const child = await playing(EPISODE)
    child.setProperty('time-pos', 60)
    child.setProperty('duration', 1800)

    const res = await seek({ mode: 'relative_on_demand', delta_s: -300 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, position_s: 0, clamped: 'begin' })
    expect(child.sent('seek')).toEqual([['seek', 0, 'absolute']])
    expect(fakeMpv.children).toHaveLength(1)
  })
})

describe('relative_back_from_live while already on the shim', () => {
  // spec: playback/post-seek-with-relative-back-from-live-on-already-shim-playback-is-a-pure-seek
  it('600 at time-pos about 6 h: seek -600 relative on the same mpv, no respawn, rewound_s 600 and no swapped key', async () => {
    setup()
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', SHIM_DURATION_S)
    })
    await playing(LIVE)
    const first = await seek({ mode: 'relative_back_from_live', position_s: 60 })
    expect(first.statusCode).toBe(200)
    const shim = fakeMpv.latest()
    expect(isShim(shim)).toBe(true)
    await flushIo()
    expect(getState().state).toBe('playing')
    shim.setProperty('seekable', true)
    shim.setProperty('time-pos', SHIM_DURATION_S - 60)
    // mpv's RAM cache only: 100 s. Bounding the rewind by it would refuse 600 s.
    shim.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: SHIM_DURATION_S - 160, end: SHIM_DURATION_S - 60 }] })
    const seeksBefore = shim.sent('seek').length

    const res = await seek({ mode: 'relative_back_from_live', position_s: 600 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, rewound_s: 600 })
    expect(res.json()).not.toHaveProperty('swapped')
    expect(shim.sent('seek').slice(seeksBefore)).toEqual([['seek', -600, 'relative']])
    expect(shim.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(2)
  })
})
