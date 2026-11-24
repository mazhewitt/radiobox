/**
 * Playback: a failed shim → live auto-swap is retried once at the shim's EOF
 * and then surfaces as an error on /state, and relative_within_buffer with a
 * negative delta past the shim's time-pos is refused without seeking.
 * Driven through the real resolver routes (registerPlayRoute, which also
 * registers /seek and /state) against a fake mpv serving real IPC
 * (tests/support/fakeMpv.ts); only process/timer/network boundaries are faked.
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
import { registerPlayRoute } from '../../../src/playRoute.js'
import type { Resolver } from '../../../src/resolver/index.js'

// ── Fixtures ──────────────────────────────────────────────────────────────────

const STATION = 'bbc_radio_fourfm'
const UK_BASE = (process.env.RADIOBOX_LIVE_HLS_BASE_URL
  ?? process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks').replace(/\/$/, '')
const UK_MASTER_URL = `${UK_BASE}/${STATION}.m3u8`

const LIVE_UK: ContentRef = {
  url: UK_MASTER_URL,
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  cookieRequired: false,
  stationId: STATION,
}

const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

// ── The network boundary: every fetch (the HEAD probe; a TTS call would land here too) ──

interface FetchCall { url: string; method: string | undefined }
let fetchCalls: FetchCall[] = []
let probeAnswer: () => Promise<Response> = async () => new Response(null, { status: 200 })

function stubFetch(): void {
  fetchCalls = []
  probeAnswer = async () => new Response(null, { status: 200 })
  vi.stubGlobal('fetch', vi.fn(async (input: unknown, init?: { method?: string }) => {
    fetchCalls.push({ url: String(input), method: init?.method })
    return probeAnswer()
  }))
}

// ── Helpers ───────────────────────────────────────────────────────────────────

let app: FastifyInstance

function getStateRoute() {
  return drive(app.inject({ method: 'GET', url: '/state' }))
}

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

async function onShim(ref: ContentRef, positionS = 600): Promise<FakeMpvChild> {
  await playing(ref)
  const res = await seek({ mode: 'relative_back_from_live', position_s: positionS })
  expect(res.statusCode).toBe(200)
  const shim = fakeMpv.latest()
  expect(isShim(shim)).toBe(true)
  await flushIo()
  expect(getState().state).toBe('playing')
  return shim
}

beforeAll(async () => {
  app = Fastify()
  registerPlayRoute(app, { resolver: {} as Resolver })
  initAudioOut('alsa')
  initMpvIpcSocketPath(fakeMpv.socketPath)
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

// ── Auto-swap failure, retried once at EOF ──────────────────────────────────

describe('a failed auto-swap is retried once at the shim EOF, then surfaces as an error', () => {
  /**
   * How the master-URL start fails when the auto-swap is attempted. The
   * auto-swap checks the master URL before it kills the shim, so these are
   * the failures after which the shim is still there to reach EOF.
   */
  const MASTER_FAILURES: Array<{ cause: string, answer: () => Promise<Response> }> = [
    { cause: 'a network error', answer: async () => { throw new Error('network down') } },
    { cause: 'a BBC 5xx', answer: async () => new Response(null, { status: 503 }) },
  ]

  /** On the shim near its edge with the master URL failing: the auto-swap aborts, the shim keeps playing. */
  async function autoSwapFailedNearEdge(answer: () => Promise<Response>): Promise<FakeMpvChild> {
    shimDuration(5400)
    const shim = await onShim(LIVE_UK)
    probeAnswer = answer
    shim.emitProperty('playback-time', 5400 - 10)
    await advance(100)
    expect(fetchCalls).toEqual([{ url: UK_MASTER_URL, method: 'HEAD' }])
    expect(fakeMpv.children).toHaveLength(2)
    expect(shim.signals).toEqual([])
    expect(getState().state).toBe('playing')
    return shim
  }

  for (const { cause, answer } of MASTER_FAILURES) {
    // spec: playback/auto-swap-failure-is-retried-once-before-surfacing-as-a-stall
    it(`after ${cause}, the retried start fails: error playback_stalled_repeatedly, reported by /state`, async () => {
      setup()
      const shim = await autoSwapFailedNearEdge(answer)
      // The retried start itself fails: spawning the master mpv throws (e.g. EAGAIN).
      fakeMpv.onSpawn((c) => {
        if (c.url === UK_MASTER_URL) throw Object.assign(new Error('spawn mpv EAGAIN'), { code: 'EAGAIN' })
      })

      shim.emitProperty('eof-reached', true)
      await advance(2000)

      // The retry happened: the shim was killed and the master URL spawned once more.
      expect(shim.signals).toEqual(['SIGTERM'])
      expect(fakeMpv.children).toHaveLength(3)
      expect(fakeMpv.latest().url).toBe(UK_MASTER_URL)
      await advance(2000)
      expect(fakeMpv.children).toHaveLength(3)
      // The playback_stalled_repeatedly path: the swap's own failure, not an mpv exit.
      expect(getState().state).toBe('error')
      const res = await getStateRoute()
      expect(res.statusCode).toBe(200)
      expect(res.json()).toMatchObject({ state: 'error', stationId: STATION })
      expect(res.json().error.message).toMatch(/^shim→live swap failed: /)
    })

    // spec: playback/auto-swap-failure-is-retried-once-before-surfacing-as-a-stall
    it(`after ${cause}, the retried mpv is spawned and exits on the failed load: the unexpected-exit error, reported by /state`, async () => {
      setup()
      const shim = await autoSwapFailedNearEdge(answer)

      shim.emitProperty('eof-reached', true)
      await advance(2000)
      expect(shim.signals).toEqual(['SIGTERM'])
      expect(fakeMpv.children).toHaveLength(3)
      const retried = fakeMpv.latest()
      expect(retried.url).toBe(UK_MASTER_URL)

      retried.exit(2)
      await advance(2000)

      expect(getState().state).toBe('error')
      const res = await getStateRoute()
      expect(res.statusCode).toBe(200)
      expect(res.json()).toMatchObject({ state: 'error', stationId: STATION })
      expect(res.json().error.message).toBe('mpv exited unexpectedly with code 2')
      expect(fakeMpv.children).toHaveLength(3)
    })
  }
})

// ── relative_within_buffer negative, past the rewind window ──────────────────

describe('POST /seek relative_within_buffer with a negative delta past the shim time-pos', () => {
  // spec: playback/post-seek-with-relative-within-buffer-negative-past-the-rewind-window
  it('refuses seek_out_of_buffer with time-pos as buffered_s, without seeking; the shim keeps playing', async () => {
    setup()
    shimDuration(21_600)
    const shim = await onShim(LIVE_UK)
    shim.setProperty('seekable', true)
    shim.setProperty('time-pos', 600)
    // Only mpv's RAM cache, a narrow window around the position: read as the
    // headroom it would give time-pos - 590 = 10s, not the 600s asserted below.
    shim.setProperty('demuxer-cache-state', { 'seekable-ranges': [{ start: 590, end: 610 }] })
    const seeksBefore = shim.sent('seek').length

    const res = await seek({ mode: 'relative_within_buffer', delta_s: -1800 })

    expect(res.statusCode).toBe(200)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'seek_out_of_buffer', buffered_s: 600 } })
    expect(shim.sent('seek')).toHaveLength(seeksBefore)
    expect(fakeMpv.children).toHaveLength(2)
    expect(shim.signals).toEqual([])
    expect(shim.exited).toBe(false)
    expect(getState().state).toBe('playing')
  })
})
