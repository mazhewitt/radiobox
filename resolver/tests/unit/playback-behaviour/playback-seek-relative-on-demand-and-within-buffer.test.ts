/**
 * POST /seek on the resolver: relative_on_demand moving an episode by a signed
 * delta, and relative_within_buffer on live radio (forward inside the shim's
 * buffer, forward across the live edge, forward on the master URL, and a
 * negative delta on the shim reusing the rewind pre-check).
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

/** Play live radio, rewind once so mpv is on the shim, and return the shim child. */
async function onShim(): Promise<FakeMpvChild> {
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
  return shim
}

/** Put the shim `behindS` seconds behind the snapshot's live edge. */
function behindLiveEdge(shim: FakeMpvChild, behindS: number): number {
  const timePos = SHIM_DURATION_S - behindS
  shim.setProperty('seekable', true)
  shim.setProperty('time-pos', timePos)
  shim.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: timePos - 100, end: SHIM_DURATION_S }] })
  return timePos
}

describe('relative_on_demand signed delta', () => {
  // spec: playback/post-seek-with-relative-on-demand-moves-on-demand-position-by-signed-delta
  it('-300 on an 1800 s episode at 600: seek 300 absolute, position_s 300, clamped null', async () => {
    setup()
    const child = await playing(EPISODE)
    child.setProperty('time-pos', 600)
    child.setProperty('duration', 1800)

    const res = await seek({ mode: 'relative_on_demand', delta_s: -300 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, position_s: 300, clamped: null })
    expect(child.sent('seek')).toEqual([['seek', 300, 'absolute']])
    expect(fakeMpv.children).toHaveLength(1)
  })
})

describe('relative_within_buffer', () => {
  // spec: playback/post-seek-with-relative-within-buffer-forward-inside-the-buffer-is-a-pure-seek
  it('+120 on the shim 600 s behind live: seek +120 relative, status seeked with the new position, no respawn', async () => {
    setup()
    const shim = await onShim()
    const timePos = behindLiveEdge(shim, 600)
    shim.respond('seek', (cmd, c) => {
      c.setProperty('time-pos', timePos + (cmd.command?.[1] as number))
      return undefined
    })
    const seeksBefore = shim.sent('seek').length

    const res = await seek({ mode: 'relative_within_buffer', delta_s: 120 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, status: 'seeked', position_s: timePos + 120 })
    expect(shim.sent('seek').slice(seeksBefore)).toEqual([['seek', 120, 'relative']])
    expect(shim.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(2)
    expect(isShim(fakeMpv.latest())).toBe(true)
  })

  // spec: playback/post-seek-with-relative-within-buffer-forward-across-the-live-edge-swaps-to-master
  it('+600 on the shim 300 s behind live: kills the shim, restarts on the master URL, swapped_to_live once playing', async () => {
    setup()
    const shim = await onShim()
    behindLiveEdge(shim, 300)
    const seeksBefore = shim.sent('seek').length

    const res = await seek({ mode: 'relative_within_buffer', delta_s: 600 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, status: 'swapped_to_live' })
    expect(shim.sent('seek').slice(seeksBefore)).toEqual([])
    expect(shim.exited).toBe(true)
    expect(fakeMpv.children).toHaveLength(3)
    const master = fakeMpv.latest()
    expect(master.url).toBe(MASTER_URL)
    expect(getState().state).toBe('playing')
  })

  // spec: playback/post-seek-with-relative-within-buffer-forward-on-master-url-is-at-live-edge
  it('+60 on the master URL: no mpv mutation, status at_live_edge', async () => {
    setup()
    const child = await playing(LIVE)
    const commandsBefore = child.commands.length

    const res = await seek({ mode: 'relative_within_buffer', delta_s: 60 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, status: 'at_live_edge' })
    const mutating = child.commands.slice(commandsBefore).filter((c) => c.command?.[0] !== 'get_property')
    expect(mutating).toEqual([])
    expect(child.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(1)
  })

  // spec: playback/post-seek-with-relative-within-buffer-negative-on-shim-path-reuses-rewind-precheck
  it('-300 on the shim at time-pos about 600: reads seekable and time-pos, seek -300 relative, status seeked with rewound_s 300', async () => {
    setup()
    const shim = await onShim()
    shim.setProperty('seekable', true)
    shim.setProperty('time-pos', 600)
    // mpv's RAM cache only: 100 s. The rewind pre-check bounds by time-pos, not by this.
    shim.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: 500, end: 600 }] })
    const commandsBefore = shim.commands.length
    const seeksBefore = shim.sent('seek').length

    const res = await seek({ mode: 'relative_within_buffer', delta_s: -300 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, status: 'seeked', rewound_s: 300 })
    const reads = shim.commands.slice(commandsBefore)
      .filter((c) => c.command?.[0] === 'get_property').map((c) => c.command?.[1])
    expect(reads).toContain('seekable')
    expect(reads).toContain('time-pos')
    expect(shim.sent('seek').slice(seeksBefore)).toEqual([['seek', -300, 'relative']])
    expect(shim.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(2)
  })
})
