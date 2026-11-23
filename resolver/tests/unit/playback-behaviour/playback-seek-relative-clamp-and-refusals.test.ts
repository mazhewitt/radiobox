/**
 * seek_relative on the resolver side for the clamp and refusal cases the
 * playback spec names: +60 near the end of a podcast, +60 on the master live
 * URL, and -1800 on a shim holding about 600 s. POST /seek (registerSeekRoute
 * + Fastify inject) against a fake mpv serving real IPC on a unix socket
 * (tests/support/fakeMpv.ts). The orchestrator half of each scenario (the
 * body it POSTs, the phrase it speaks) is pinned in
 * crates/radiobox-orchestrator/src/skills/playback_control/seek_resume_tests.rs.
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

/** Seekable range the short shim reports: about ten minutes. */
const SHIM_SEEKABLE_S = 600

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

describe('seek_relative clamps and refusals on the resolver', () => {
  // spec: playback/seek-relative-60-while-playing-a-bbc-podcast-near-the-end-clamps-and-speaks-end-phrasing
  it('+60 on a podcast of 1800 s at 1750: seeks mpv to 1798 absolute, position_s 1798, clamped end', async () => {
    setup()
    const child = await playing(EPISODE)
    child.setProperty('time-pos', 1750)
    child.setProperty('duration', 1800)

    const res = await seek({ mode: 'relative_on_demand', delta_s: 60 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, position_s: 1798, clamped: 'end' })
    expect(child.sent('seek')).toEqual([['seek', 1798, 'absolute']])
    expect(fakeMpv.children).toHaveLength(1)
  })

  // spec: playback/seek-relative-60-while-playing-bbc-live-at-live-edge-is-a-polite-refusal
  it('+60 on the master live URL: status at_live_edge, no seek IPC, no kill, no respawn', async () => {
    setup()
    const master = await playing(LIVE)
    expect(master.url).toBe(MASTER_URL)

    const res = await seek({ mode: 'relative_within_buffer', delta_s: 60 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, status: 'at_live_edge' })
    expect(master.sent('seek')).toEqual([])
    expect(master.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(1)
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', stationId: STATION })
  })

  // spec: playback/seek-relative-1800-while-playing-bbc-live-in-rewound-mode-past-the-buffer
  it('-1800 on a shim with about 600 s seekable: ok false seek_out_of_buffer with the observed buffer, no seek IPC', async () => {
    setup()
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', SHIM_SEEKABLE_S)
    })
    await playing(LIVE)
    const first = await seek({ mode: 'relative_back_from_live', position_s: 60 })
    expect(first.statusCode).toBe(200)
    const shim = fakeMpv.latest()
    expect(isShim(shim)).toBe(true)
    await flushIo()
    expect(getState().state).toBe('playing')
    shim.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: 0, end: SHIM_SEEKABLE_S }] })
    shim.setProperty('time-pos', SHIM_SEEKABLE_S - 60)
    const seeksBefore = shim.sent('seek').length

    const res = await seek({ mode: 'relative_back_from_live', position_s: 1800 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'seek_out_of_buffer', buffered_s: SHIM_SEEKABLE_S - 60 } })
    expect(shim.sent('seek')).toHaveLength(seeksBefore)
    expect(shim.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(2)
  })
})
