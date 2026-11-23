/**
 * seek_relative on the resolver side, at the exact positions the playback
 * spec's scenarios name: POST /seek (registerSeekRoute + Fastify inject)
 * against a fake mpv serving real IPC on a unix socket
 * (tests/support/fakeMpv.ts). The orchestrator half of each scenario (the
 * body it POSTs, the phrase it speaks) is pinned in
 * crates/radiobox-orchestrator/src/skills/playback_control/seek_relative_dispatch_tests.rs.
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

/** Snapshot length every shim child reports. */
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

/** Live radio rewound onto the shim, `behindS` seconds behind its live edge. */
async function shimBehindLiveEdge(behindS: number): Promise<FakeMpvChild> {
  fakeMpv.onSpawn((c) => {
    if (isShim(c)) c.setProperty('duration', SHIM_DURATION_S)
  })
  await playing(LIVE)
  const res = await seek({ mode: 'relative_back_from_live', position_s: behindS })
  expect(res.statusCode).toBe(200)
  const shim = fakeMpv.latest()
  expect(isShim(shim)).toBe(true)
  await flushIo()
  expect(getState().state).toBe('playing')
  shim.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: 0, end: SHIM_DURATION_S }] })
  shim.setProperty('time-pos', SHIM_DURATION_S - behindS)
  return shim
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

describe('seek_relative on the resolver', () => {
  // spec: playback/seek-relative-300-while-playing-a-bbc-podcast-at-600s
  it('-300 on a podcast at 600 s: seeks mpv to 300 absolute, position_s 300, clamped null', async () => {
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

  // spec: playback/seek-relative-120-while-playing-bbc-live-in-rewound-mode-stays-within-buffer
  it('+120 on the shim 600 s behind live: seek +120 relative on the same mpv, status seeked with the new position', async () => {
    setup()
    const shim = await shimBehindLiveEdge(600)
    const seeksBefore = shim.sent('seek').length
    shim.respond('seek', (_cmd, c) => { c.setProperty('time-pos', SHIM_DURATION_S - 480); return undefined })

    const res = await seek({ mode: 'relative_within_buffer', delta_s: 120 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, status: 'seeked', position_s: SHIM_DURATION_S - 480 })
    expect(shim.sent('seek').slice(seeksBefore)).toEqual([['seek', 120, 'relative']])
    expect(shim.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(2)
  })

  // spec: playback/seek-relative-600-while-playing-bbc-live-in-rewound-mode-crosses-the-live-edge
  it('+600 on the shim 300 s behind live: kills the shim, restarts on the master URL, status swapped_to_live', async () => {
    setup()
    const shim = await shimBehindLiveEdge(300)
    const seeksBefore = shim.sent('seek').length

    const res = await seek({ mode: 'relative_within_buffer', delta_s: 600 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, status: 'swapped_to_live' })
    expect(shim.sent('seek')).toHaveLength(seeksBefore)
    expect(shim.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(3)
    expect(fakeMpv.latest().url).toBe(MASTER_URL)
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', stationId: STATION })
  })
})
