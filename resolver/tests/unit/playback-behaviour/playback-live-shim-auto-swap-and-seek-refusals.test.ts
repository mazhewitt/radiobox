/**
 * Playback: the silent live-shim auto-swap and the /seek refusals when nothing (live) is playing,
 * driven through the real resolver routes (registerPlayRoute, which also
 * registers /seek) against a fake mpv serving real IPC (tests/support/fakeMpv.ts).
 *
 * Only process/timer/network boundaries are faked: mpv, the timers, and
 * `fetch` (the auto-swap's HEAD probe, and any TTS call would show up there).
 *
 * The resolver has no Spotify provider of its own: Spotify plays through
 * librespot and the resolver's mpv is stopped for it, so "the current provider
 * is Spotify" is, at the resolver, a stopped Player after live radio.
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

const EPISODE: ContentRef = {
  url: 'https://media.example.invalid/podcasts/episode-1.mp3',
  title: 'Episode 1',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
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

/** Live radio played, then stopped for Spotify (the resolver's view of a Spotify handoff). */
async function stoppedForSpotify(): Promise<void> {
  await playing(LIVE_UK)
  await drive(stopPlayback())
  expect(['idle', 'stopped']).toContain(getState().state)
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

// ── Auto-swap ─────────────────────────────────────────────────────────────────

describe('automatic shim → live swap', () => {
  // spec: playback/auto-swap-fires-when-shim-playback-catches-up-to-live
  it('fires on its own near the snapshot edge: master playing, no TTS, no command issued', async () => {
    setup()
    shimDuration(5400)
    const shim = await onShim(LIVE_UK)
    const childrenBefore = fakeMpv.children.length
    const otherSpawnsBefore = fakeMpv.otherSpawns.length

    // No voice command, no HTTP request: only playback advancing to < 45 s from the end.
    shim.emitProperty('playback-time', 5400 - 30)
    await advance(2000)

    expect(shim.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(childrenBefore + 1)
    const master = fakeMpv.latest()
    expect(master.url).toBe(UK_MASTER_URL)
    await flushIo()
    expect(getState()).toMatchObject({ state: 'playing', stationId: STATION })
    // Nothing spoken: the only network call is the HEAD probe, and no other process (piper) ran.
    expect(fetchCalls).toEqual([{ url: UK_MASTER_URL, method: 'HEAD' }])
    expect(fakeMpv.otherSpawns).toHaveLength(otherSpawnsBefore)
  })
})

// ── /seek refusals when nothing (live) is playing ───────────────────────────

describe('POST /seek live_edge with nothing live playing', () => {
  // spec: playback/post-seek-with-mode-live-edge-when-nothing-live-is-playing
  it('live_edge when idle, on-demand or Spotify: 409 no_active_live_playback, no mpv mutated', async () => {
    setup()
    // idle
    let res = await seek({ mode: 'live_edge' })
    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_live_playback' } })
    expect(fakeMpv.children).toHaveLength(0)

    // on-demand episode
    const episode = await playing(EPISODE)
    const sentBefore = episode.sent('seek').length
    res = await seek({ mode: 'live_edge' })
    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_live_playback' } })
    expect(fakeMpv.children).toHaveLength(1)
    expect(episode.signals).toEqual([])
    expect(episode.sent('seek')).toHaveLength(sentBefore)
    expect(getState().state).toBe('playing')
    await drive(stopPlayback())

    // Spotify
    await stoppedForSpotify()
    const count = fakeMpv.children.length
    res = await seek({ mode: 'live_edge' })
    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_live_playback' } })
    expect(fakeMpv.children).toHaveLength(count)
  })
})

describe('POST /seek relative_within_buffer with nothing live playing', () => {
  // spec: playback/post-seek-with-relative-within-buffer-when-nothing-live-is-playing
  it('relative_within_buffer when idle, on-demand or Spotify: 409 no_active_live_playback', async () => {
    setup()
    let res = await seek({ mode: 'relative_within_buffer', delta_s: 60 })
    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_live_playback' } })

    const episode = await playing(EPISODE)
    res = await seek({ mode: 'relative_within_buffer', delta_s: 60 })
    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_live_playback' } })
    expect(episode.sent('seek')).toEqual([])
    await drive(stopPlayback())

    await stoppedForSpotify()
    res = await seek({ mode: 'relative_within_buffer', delta_s: 60 })
    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_live_playback' } })
  })
})

describe('POST /seek with nothing playing', () => {
  // spec: playback/post-seek-with-nothing-playing
  it('idle, absolute position_s 0: 409 no_active_playback', async () => {
    setup()
    expect(getState().state).toBe('idle')

    const res = await seek({ position_s: 0 })

    expect(res.statusCode).toBe(409)
    expect(res.json()).toEqual({ ok: false, error: { kind: 'no_active_playback' } })
    expect(fakeMpv.children).toHaveLength(0)
  })
})
