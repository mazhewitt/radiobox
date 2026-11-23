/**
 * live-radio rewind scenarios not pinned elsewhere: the UK session's feed
 * across the shim route and every swap back, the silent auto-swap's gap,
 * and a programme restart near the 6 h edge. Same harness as liveShim.test.ts:
 * a fake mpv on a real IPC socket, a fake clock, and a stubbed `fetch` as the
 * only network boundary.
 */
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, advance, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerSeekRoute } from '../../../src/seekRoute.js'
import { registerLiveShimRoute } from '../../../src/liveShimRoute.js'
import { WATCHDOG_RESPAWN_SETTLE_MS } from '../../../src/watchdogRespawn.js'

const STATION = 'bbc_radio_fourfm'
const UK_BASE = (process.env.RADIOBOX_LIVE_HLS_BASE_URL
  ?? process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks').replace(/\/$/, '')
const UK_MASTER_URL = `${UK_BASE}/${STATION}.m3u8`
const SHIM_URL = `http://127.0.0.1:${parseInt(process.env.PORT ?? '3000', 10)}/live-shim/${STATION}.m3u8`
const UK_VARIANT_NOREWIND = `${UK_BASE}/${STATION}/${STATION}.norewind.m3u8`
const UK_VARIANT_REWIND = `${UK_BASE}/${STATION}/${STATION}.rewind.m3u8`

const LIVE_UK: ContentRef = {
  url: UK_MASTER_URL,
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  cookieRequired: false,
  stationId: STATION,
}

const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

// ── The network boundary: every fetch, routed by URL ─────────────────────────

interface FetchCall { url: string; method: string | undefined }
let fetchCalls: FetchCall[] = []
let probeAnswer: () => Promise<Response> = async () => new Response(null, { status: 200 })

const MASTER_BODY = `#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=320000\n${UK_VARIANT_NOREWIND}\n`
const REWIND_BODY = '#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:6.4,\nseg-1.ts\n'

function stubFetch(): void {
  fetchCalls = []
  probeAnswer = async () => new Response(null, { status: 200 })
  vi.stubGlobal('fetch', vi.fn(async (input: unknown, init?: { method?: string }) => {
    const url = String(input)
    fetchCalls.push({ url, method: init?.method })
    if (init?.method === 'HEAD') return probeAnswer()
    if (url === UK_VARIANT_REWIND) return new Response(REWIND_BODY, { status: 200 })
    return new Response(MASTER_BODY, { status: 200 })
  }))
}

let app: FastifyInstance

function seek(body: Record<string, unknown>) {
  return drive(app.inject({ method: 'POST', url: '/seek', payload: body }))
}

function shimDuration(durationS: number): void {
  fakeMpv.onSpawn((c) => {
    if (isShim(c)) c.setProperty('duration', durationS)
  })
}

async function playing(ref: ContentRef): Promise<FakeMpvChild> {
  await drive(startPlayback(ref))
  const child = fakeMpv.latest()
  await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
  await flushIo()
  expect(getState().state).toBe('playing')
  return child
}

/** Rewind `positionS` from wherever the session is; returns the playing shim. */
async function rewind(positionS = 600): Promise<FakeMpvChild> {
  const res = await seek({ mode: 'relative_back_from_live', position_s: positionS })
  expect(res.statusCode).toBe(200)
  const shim = fakeMpv.latest()
  expect(isShim(shim)).toBe(true)
  await flushIo()
  expect(getState().state).toBe('playing')
  return shim
}

beforeAll(async () => {
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
  app = Fastify()
  registerSeekRoute(app)
  registerLiveShimRoute(app)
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

function setup(): void {
  useFakeClock()
  stubFetch()
  fakeMpv.defaults({ autoPlay: true })
}

describe('live-radio: a UK session stays on the UK feed through rewind and back', () => {
  // spec: live-radio/a-uk-session-never-picks-up-the-ww-feed-on-rewind
  it('shim URL has no feed query, the shim derives the UK rewind variant, and live_edge, auto-swap and EOF retry all return to the UK master', async () => {
    setup()
    shimDuration(5400)
    await playing(LIVE_UK)

    // Rewind: the shim URL carries no feed query.
    const shim1 = await rewind()
    expect(shim1.url).toBe(SHIM_URL)
    expect(shim1.url).not.toContain('?')

    // The shim endpoint, invoked with that URL, derives the variant from the UK base.
    const manifest = await drive(app.inject({
      method: 'GET', url: `/live-shim/${STATION}.m3u8`, remoteAddress: '127.0.0.1',
    }))
    expect(manifest.statusCode).toBe(200)
    expect(manifest.body).toContain('#EXT-X-PLAYLIST-TYPE:VOD')
    expect(fetchCalls.map((c) => c.url)).toEqual([UK_MASTER_URL, UK_VARIANT_REWIND])

    // Swap back 1: explicit live_edge.
    await seek({ mode: 'live_edge' })
    expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)
    await flushIo()

    // Swap back 2: auto-swap near the snapshot edge.
    const shim2 = await rewind()
    shim2.emitProperty('playback-time', 5400 - 30)
    await advance(2000)
    expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)
    await flushIo()

    // Swap back 3: EOF retry after an unreachable probe.
    const shim3 = await rewind()
    probeAnswer = async () => new Response(null, { status: 503 })
    shim3.emitProperty('playback-time', 5400 - 10)
    await advance(100)
    shim3.emitProperty('eof-reached', true)
    await advance(2000)
    expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)

    const masters = fakeMpv.children.filter((c) => !isShim(c)).map((c) => c.url)
    expect(masters).toEqual([UK_MASTER_URL, UK_MASTER_URL, UK_MASTER_URL, UK_MASTER_URL])
    expect(fetchCalls.some((c) => c.url.includes('/nonuk/'))).toBe(false)
  })
})

describe('live-radio: listener who rewound and then listened all the way back to live edge', () => {
  // spec: live-radio/listener-who-rewound-and-then-listened-all-the-way-back-to-live-edge
  it('swaps silently to the master at the live edge, with only the kill-and-respawn gap', async () => {
    setup()
    shimDuration(5400)
    await playing(LIVE_UK)
    const shim = await rewind()
    let killedAt: number | null = null
    let respawnedAt: number | null = null
    shim.on('exit', () => { killedAt = Date.now() })
    fakeMpv.onSpawn((c) => { if (!isShim(c)) respawnedAt = Date.now() })
    fetchCalls = []

    // No voice command: only a playback-time update inside the 45 s zone.
    shim.emitProperty('playback-time', 5400 - 30)
    await advance(4000)

    expect(shim.signals).toEqual(['SIGTERM'])
    const master = fakeMpv.latest()
    expect(master.url).toBe(UK_MASTER_URL)
    // Forward from the live edge: no positioned start, no seek.
    expect(master.arg('--start')).toBeUndefined()
    expect(master.sent('seek')).toEqual([])
    expect(getState()).toMatchObject({ state: 'playing', stationId: STATION })
    // Silent: the only network traffic is the HEAD probe, no TTS / speak request.
    expect(fetchCalls).toEqual([{ url: UK_MASTER_URL, method: 'HEAD' }])
    // The gap is the kill-and-respawn settle only.
    expect(killedAt).not.toBeNull()
    expect(respawnedAt).not.toBeNull()
    expect(respawnedAt! - killedAt!).toBeLessThanOrEqual(WATCHDOG_RESPAWN_SETTLE_MS + 100)
  })
})

describe('live-radio: programme restart at the edge of the rewind window', () => {
  // spec: live-radio/programme-restart-at-the-edge-of-the-rewind-window
  it('a 5 h 50 min rewind inside a 6 h snapshot lands on target', async () => {
    setup()
    shimDuration(21_600)
    const master = await playing(LIVE_UK)

    const res = await seek({ mode: 'relative_back_from_live', position_s: 21_000 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: true, rewound_s: 21_000, swapped: true })
    expect(master.signals).toEqual(['SIGTERM'])
    const shim = fakeMpv.latest()
    expect(shim.url).toBe(SHIM_URL)
    expect(shim.arg('--start')).toBe('-21000')
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', stationId: STATION, duration: 21_600 })
  })
})
