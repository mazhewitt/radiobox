/**
 * Row G of openspec/changes/resolver-playback-pause-and-respawn-fixes
 * (open question c2 of .scratch/architecture-debt-survey/07, decided
 * 2026-09-29): a zone reroute keeps a paused stream paused. `speaker-zones`
 * ADDED requirement "A zone reroute keeps a paused stream paused": an explicit
 * `/output/zone` switch and the reachability fallback to the kitchen both
 * respawn paused content paused on the new zone's sink (decided: "both
 * respawn paused when the stream was paused"), with no audio on either zone,
 * and the next `/unpause` resumes that mpv in place (on-demand near its paused
 * position) without a new `/play` or another spawn. Content that was playing
 * when it was moved keeps playing (zone.test.ts pins that).
 *
 * "Runs unpaused" is judged on the fake mpv's own `pause` property: a live
 * child whose `pause` is not true would be audible once mpv loads the file,
 * so every live child is brought to "loaded" (idle-active=false) before the
 * assertion, as a real mpv would get there by itself.
 *
 * Public surface only (ADR 0001 step 1): the HTTP routes (registerPlayRoute,
 * which also registers the zone and /seek routes) against the fake mpv. The
 * composition-root wiring (the reroute injected into zone state, the PipeWire
 * controller, the reachability monitor) comes from tests/support/playerWiring.ts.
 * Only external boundaries are faked: mpv and the PipeWire CLIs
 * (node:child_process) and the AirPlay sidecar (global fetch).
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const pw = vi.hoisted(() => {
  // pw-dump: both zone sinks present in the graph. pactl: no pulse clients.
  const dump = JSON.stringify([
    { type: 'PipeWire:Interface:Node', info: { props: { 'node.name': 'kitchen', 'media.class': 'Audio/Sink' } } },
    { type: 'PipeWire:Interface:Node', info: { props: { 'node.name': 'living_room', 'media.class': 'Audio/Sink' } } },
  ])
  const exec = (cmd: string, ...rest: unknown[]) => {
    const cb = rest.find((a) => typeof a === 'function') as ((err: Error | null, stdout: string, stderr: string) => void) | undefined
    setImmediate(() => {
      if (cmd === 'pw-dump') cb?.(null, dump, '')
      else if (cmd.startsWith('pactl -f json list sink-inputs')) cb?.(null, '[]', '')
      else cb?.(Object.assign(new Error(`exec ${cmd}: not faked (rowG)`), { code: 127 }), '', '')
    })
    return { on: () => {} }
  }
  return { exec }
})

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig, { exec: pw.exec })))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import Fastify, { type FastifyInstance } from 'fastify'
import { fakeMpv, flushIo, waitUntil, useFakeClock, advance, advanceUntil, drive, type FakeMpvChild } from '../../support/fakeMpv.js'
import { wirePlayer, type PlayerWiring } from '../../support/playerWiring.js'
import {
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  pausePlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerPlayRoute } from '../../../src/playRoute.js'
import type { Resolver } from '../../../src/resolver/index.js'

const EPISODE: ContentRef = {
  url: 'https://media.example.invalid/podcasts/episode-1.mp3',
  title: 'Episode 1',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
  programmeId: 'b006qshd',
  episodePid: 'p0episode1',
}

const LIVE: ContentRef = {
  url: 'https://live.example.invalid/bbc_radio_fourfm/master.m3u8',
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  cookieRequired: false,
  stationId: 'bbc_radio_fourfm',
}

// Live radio on BBC's UK master URL, as /play builds it, so a rewind /seek
// swaps it onto the live shim.
const UK_BASE = (process.env.RADIOBOX_LIVE_HLS_BASE_URL
  ?? process.env.RADIOBOX_LIVE_DASH_BASE_URL
  ?? 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks').replace(/\/$/, '')
const LIVE_UK: ContentRef = { ...LIVE, url: `${UK_BASE}/bbc_radio_fourfm.m3u8` }
const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

// ── The AirPlay sidecar, faked at its HTTP boundary ─────────────────────────

const SIDECAR = 'http://127.0.0.1:8730'
let sidecarReachable = true
/** Ordered log of sidecar session calls. */
let sessions: string[] = []

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } })
}

async function fakeFetch(input: string | URL | Request, init?: RequestInit): Promise<Response> {
  const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url
  if (url === `${SIDECAR}/status`) return json({ reachable: sidecarReachable, volume_percent: 30 })
  if (url === `${SIDECAR}/session`) {
    const { action } = JSON.parse(String(init?.body)) as { action: string }
    sessions.push(action)
    return json({ streaming: action === 'start' })
  }
  throw new Error(`rowG: unexpected fetch ${url}`)
}

// ── Harness wiring ───────────────────────────────────────────────────────────

let app: FastifyInstance
let wiring: PlayerWiring | null = null
let zoneDir: string
let zoneFile = 0

const resolver = {
  resolveContent: vi.fn(async () => { throw new Error('rowG: resolveContent not expected') }),
  searchAudio: vi.fn(async () => { throw new Error('rowG: searchAudio not expected') }),
} as unknown as Resolver

function device(child: FakeMpvChild): string | true | undefined {
  return child.arg('--audio-device')
}

async function subscribed(child: FakeMpvChild): Promise<void> {
  await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
  await flushIo()
}

/** Start `ref` and bring its mpv to `playing` at `positionS`. */
async function playAt(ref: ContentRef, positionS: number): Promise<FakeMpvChild> {
  await startPlayback(ref)
  const child = fakeMpv.latest()
  await subscribed(child)
  child.play()
  child.tickPlaybackTime(positionS)
  await flushIo()
  expect(getState()).toMatchObject({ state: 'playing', mediaTime: positionS })
  return child
}

/** The n-th spawned mpv reaches `playing`. */
async function nextPlaying(n: number): Promise<FakeMpvChild> {
  const child = await fakeMpv.waitForChild(n)
  await subscribed(child)
  child.play()
  await flushIo()
  return child
}

/**
 * Every live mpv loads its file, as a real one does by itself: a child that
 * has not reported idle-active=false yet does now (`pause` decides whether
 * it is then audible).
 */
async function loadLiveChildren(): Promise<void> {
  for (const child of fakeMpv.children) {
    if (child.exited) continue
    await subscribed(child)
    if (child.properties['idle-active'] !== false) child.play()
  }
  await flushIo()
}

/** Live mpv children that would be audible (not paused), as `#<spawn n> <audio device>`. */
function audible(): string[] {
  return fakeMpv.children.flatMap((c, i) =>
    !c.exited && c.properties.pause !== true ? [`#${i + 1} ${String(device(c))}`] : [])
}

async function post(url: string, payload?: unknown) {
  const res = await app.inject({ method: 'POST', url, ...(payload !== undefined ? { payload: payload as object } : {}) })
  return { status: res.statusCode, body: res.json() }
}

async function state(): Promise<Record<string, unknown>> {
  const res = await app.inject({ method: 'GET', url: '/state' })
  expect(res.statusCode).toBe(200)
  return res.json()
}

async function getZone() {
  return (await app.inject({ method: 'GET', url: '/output/zone' })).json()
}

/** /pause a playing stream; mpv's own pause property confirms it. */
async function pause(child: FakeMpvChild): Promise<void> {
  expect((await post('/pause')).body).toMatchObject({ state: 'paused' })
  expect(child.properties.pause).toBe(true)
  expect(audible()).toEqual([])
}

/**
 * /unpause, then the one live mpv plays: returns it. `paused` is the mpv the
 * paused switch respawned; /unpause resumes it in place, with no new spawn.
 */
async function unpauseAndPlay(paused: FakeMpvChild): Promise<FakeMpvChild> {
  const spawned = fakeMpv.children.length
  expect((await post('/unpause')).status).toBe(200)
  await loadLiveChildren()
  expect(fakeMpv.children).toHaveLength(spawned)
  const alive = fakeMpv.children.filter((c) => !c.exited)
  expect(alive).toEqual([paused])
  expect(paused.properties.pause).toBe(false)
  expect(paused.properties.ao).toBe('pipewire')
  expect((await state()).state).toBe('playing')
  return paused
}

/**
 * The zone switch respawned the paused content at once: the old mpv got its
 * SIGTERM, and the one live mpv is a new one, spawned paused on `sink`, with
 * its output released as /pause leaves mpv (`ao=null`; /unpause restores it).
 */
function respawnedPaused(old: FakeMpvChild, sink: string): FakeMpvChild {
  expect(old.signals).toEqual(['SIGTERM'])
  const alive = fakeMpv.children.filter((c) => !c.exited)
  expect(alive).toHaveLength(1)
  const child = alive[0]
  expect(child).not.toBe(old)
  expect(device(child)).toBe(`pipewire/${sink}`)
  expect(child.properties.pause).toBe(true)
  expect(child.arg('--ao')).toBe('null')
  return child
}

beforeAll(async () => {
  zoneDir = mkdtempSync(join(tmpdir(), 'rowG-zone-'))
  app = Fastify()
  registerPlayRoute(app, { resolver })
  await app.ready()
  initMpvIpcSocketPath(fakeMpv.socketPath)
})

beforeEach(async () => {
  sidecarReachable = true
  sessions = []
  vi.stubGlobal('fetch', vi.fn(fakeFetch))
  wiring?.unwire()
  wiring = await wirePlayer({
    audioOut: 'pipewire',
    zoneStatePath: join(zoneDir, `zone-${++zoneFile}.json`),
    livingRoomMonitorIntervalMs: 20,
  })
})

afterEach(async () => {
  wiring?.unwire()
  wiring = null
  await stopPlayback()
  vi.unstubAllGlobals()
  fakeMpv.reset()
  vi.mocked(resolver.resolveContent).mockClear()
})

afterAll(() => {
  rmSync(zoneDir, { recursive: true, force: true })
})

// ── Tests ────────────────────────────────────────────────────────────────────

describe('an explicit zone switch while paused', () => {
  // spec: speaker-zones/switching-zones-while-paused-stays-paused
  it('on-demand: respawns it paused on the living-room sink near its position, with no audio on either zone; /unpause resumes that mpv in place, without a new /play', async () => {
    const first = await playAt(EPISODE, 125.7)
    expect(device(first)).toBe('pipewire/kitchen')
    await pause(first)

    expect(await post('/output/zone', { zone: 'living_room' })).toEqual({ status: 200, body: { ok: true, zone: 'living_room' } })
    const moved = respawnedPaused(first, 'living_room')
    expect(moved.url).toBe(EPISODE.url)
    expect(moved.arg('--start')).toBe('125')
    await loadLiveChildren()

    expect(audible()).toEqual([])
    expect(await state()).toMatchObject({ state: 'paused', title: 'Episode 1', programme_id: 'b006qshd', episode_pid: 'p0episode1' })
    expect(await getZone()).toEqual({ zone: 'living_room', preference: 'living_room', active: true })
    // The session is still paused as far as a wake's /pause is concerned.
    expect((await post('/pause')).body).toMatchObject({ state: 'paused' })
    expect(audible()).toEqual([])

    await unpauseAndPlay(moved)
    expect(device(moved)).toBe('pipewire/living_room')
    expect(moved.signals).toEqual([])
    expect(await state()).toMatchObject({ state: 'playing', title: 'Episode 1', programme_id: 'b006qshd', episode_pid: 'p0episode1' })
    expect(resolver.resolveContent).not.toHaveBeenCalled()
  })

  // spec: speaker-zones/a-voice-zone-switch-resumes-after-the-reply
  it('live radio: respawns the station paused on the living-room sink at the live edge, with no audio; /unpause resumes it in place', async () => {
    const first = await playAt(LIVE, 300)
    await pause(first)

    expect((await post('/output/zone', { zone: 'living_room' })).body).toEqual({ ok: true, zone: 'living_room' })
    const moved = respawnedPaused(first, 'living_room')
    expect(moved.url).toBe(LIVE.url)
    expect(moved.hasArg('--start')).toBe(false)
    await loadLiveChildren()

    expect(audible()).toEqual([])
    expect(await state()).toMatchObject({ state: 'paused', title: 'BBC Radio 4', stationId: 'bbc_radio_fourfm' })

    await unpauseAndPlay(moved)
    expect(await state()).toMatchObject({ state: 'playing', title: 'BBC Radio 4', stationId: 'bbc_radio_fourfm' })
  })

  it('an /unpause that lands while the paused replacement is still loading resumes it once it loads', async () => {
    const first = await playAt(EPISODE, 80)
    await pause(first)

    await post('/output/zone', { zone: 'living_room' })
    const moved = respawnedPaused(first, 'living_room')
    expect((await state()).state).toBe('loading')

    expect((await post('/unpause')).status).toBe(200)
    await loadLiveChildren()

    expect(fakeMpv.children).toHaveLength(2)
    expect(moved.properties.pause).toBe(false)
    expect(audible()).toEqual(['#2 pipewire/living_room'])
    expect((await state()).state).toBe('playing')
  })

  it('the AirPlay session is opened for the paused content, and switching back to the kitchen while still paused closes it; each switch respawns it paused, and /unpause resumes on the kitchen', async () => {
    const first = await playAt(EPISODE, 60)
    await pause(first)

    await post('/output/zone', { zone: 'living_room' })
    const onLivingRoom = respawnedPaused(first, 'living_room')
    await loadLiveChildren()
    expect((await state()).state).toBe('paused')
    await post('/output/zone', { zone: 'kitchen' })
    const back = respawnedPaused(onLivingRoom, 'kitchen')
    expect(back.arg('--start')).toBe('60')
    await loadLiveChildren()

    expect(audible()).toEqual([])
    expect((await state()).state).toBe('paused')
    expect(sessions).toEqual(['start', 'stop'])

    await unpauseAndPlay(back)
    expect(device(back)).toBe('pipewire/kitchen')
  })

  it('a switch straight back, before the paused replacement has loaded, respawns it paused again at the same position', async () => {
    const first = await playAt(EPISODE, 60)
    await pause(first)

    await post('/output/zone', { zone: 'living_room' })
    const onLivingRoom = respawnedPaused(first, 'living_room')
    expect((await state()).state).toBe('loading')
    await post('/output/zone', { zone: 'kitchen' })
    const back = respawnedPaused(onLivingRoom, 'kitchen')
    expect(back.arg('--start')).toBe('60')
    await loadLiveChildren()

    expect(audible()).toEqual([])
    expect((await state()).state).toBe('paused')

    await unpauseAndPlay(back)
    expect(device(back)).toBe('pipewire/kitchen')
  })

  it('after /unpause the pause is over: a later switch moves the stream playing, at once', async () => {
    const first = await playAt(EPISODE, 30)
    await pause(first)
    expect((await post('/unpause')).status).toBe(200)
    await flushIo()
    expect((await state()).state).toBe('playing')

    await post('/output/zone', { zone: 'living_room' })
    expect(fakeMpv.children).toHaveLength(2)
    const second = await nextPlaying(2)
    expect(device(second)).toBe('pipewire/living_room')
    expect(second.properties.pause).not.toBe(true)
    expect((await state()).state).toBe('playing')
  })

  it('a fresh /play after a paused switch starts playing on the new zone, and its own pause/unpause resumes it in place', async () => {
    const first = await playAt(EPISODE, 90)
    await pause(first)
    await post('/output/zone', { zone: 'living_room' })
    const moved = respawnedPaused(first, 'living_room')

    const live = await playAt(LIVE, 10)
    const spawned = fakeMpv.children.length
    expect(device(live)).toBe('pipewire/living_room')
    expect(live.properties.pause).not.toBe(true)
    expect(moved.signals).toEqual(['SIGTERM'])

    await pause(live)
    expect((await post('/unpause')).status).toBe(200)
    await flushIo()
    expect(fakeMpv.children).toHaveLength(spawned)
    expect(live.signals).toEqual([])
    expect(live.properties.pause).toBe(false)
    expect((await state()).state).toBe('playing')
  })

  // A respawned shim keeps the listener's lag behind live, not its oldest
  // point ~6 h back (live-rewind-lands-on-target, .scratch/live-rewind-position-loss/01).
  it('a switch while rewound respawns the shim at the same lag behind live, not at its oldest point', async () => {
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) {
        c.setProperty('duration', 21_600)
        c.setProperty('playback-time', 21_000)
      }
    })
    await startPlayback(LIVE_UK)
    await flushIo()
    const res = await app.inject({ method: 'POST', url: '/seek', payload: { mode: 'relative_back_from_live', position_s: 600 } })
    expect(res.json()).toEqual({ ok: true, rewound_s: 600, swapped: true })
    const shim = fakeMpv.latest()
    await flushIo()
    expect(getState().state).toBe('playing')

    await post('/output/zone', { zone: 'living_room' })
    await waitUntil(() => fakeMpv.latest() !== shim)
    const moved = fakeMpv.latest()
    expect(isShim(moved)).toBe(true)
    expect(device(moved)).toBe('pipewire/living_room')
    // Real clock: a few hundred ms since the shim spawned, so the lag is ~600.
    const start = Number(moved.arg('--start'))
    expect(start).toBeLessThanOrEqual(-600)
    expect(start).toBeGreaterThanOrEqual(-605)
  })

  it('a paused switch while rewound respawns the shim paused at its lag, grown by the time paused', async () => {
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) {
        c.setProperty('duration', 21_600)
        c.setProperty('playback-time', 21_000)
      }
    })
    await startPlayback(LIVE_UK)
    await flushIo()
    await app.inject({ method: 'POST', url: '/seek', payload: { mode: 'relative_back_from_live', position_s: 600 } })
    const shim = fakeMpv.latest()
    await flushIo()
    await pause(shim)
    // Paused for 2 minutes: nobody heard them, so the lag grew by 120 s. Only
    // Date is faked, so I/O and timers keep flowing.
    vi.useFakeTimers({ toFake: ['Date'] })
    try {
      vi.setSystemTime(Date.now() + 120_000)

      await post('/output/zone', { zone: 'living_room' })
      const moved = respawnedPaused(shim, 'living_room')
      expect(isShim(moved)).toBe(true)
      const start = Number(moved.arg('--start'))
      expect(start).toBeLessThanOrEqual(-720)
      expect(start).toBeGreaterThanOrEqual(-725)
    } finally {
      vi.useRealTimers()
    }
  })

  it('after a paused swap /seek (row H keeps the pause) a switch respawns it paused, and /unpause resumes it in place', async () => {
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', 21_600)
    })
    await startPlayback(LIVE_UK)
    await flushIo()
    expect(getState().state).toBe('playing')
    await pause(fakeMpv.latest())

    // Row H: the swap seek keeps the paused session paused.
    const res = await app.inject({ method: 'POST', url: '/seek', payload: { mode: 'relative_back_from_live', position_s: 600 } })
    expect(res.statusCode).toBe(200)
    await flushIo()
    const shim = fakeMpv.latest()
    expect(isShim(shim)).toBe(true)
    expect(shim.properties.pause).toBe(true)
    expect(getState().state).toBe('paused')

    await post('/output/zone', { zone: 'living_room' })
    const moved = respawnedPaused(shim, 'living_room')
    expect(isShim(moved)).toBe(true)
    await loadLiveChildren()
    expect(audible()).toEqual([])
    expect(getState().state).toBe('paused')

    await unpauseAndPlay(moved)
  })

  it('a stale pause intent does not hold the move: after a stall respawn queued behind a /pause started the session playing, a switch moves it playing', async () => {
    useFakeClock()
    try {
      fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
      await drive(startPlayback(LIVE))
      await flushIo()
      const first = fakeMpv.latest()
      expect(getState().state).toBe('playing')
      for (let i = 0; i < 2; i++) {
        first.tickPlaybackTime(1)
        await advance(1_000, { stepMs: 100 })
      }
      first.tickPlaybackTime(1)
      const lastAdvanceAt = Date.now()
      await advance(5_600, { stepMs: 100 })
      expect(fakeMpv.children).toHaveLength(1)

      // /pause while the watchdog decides the stall respawn (the stall tick
      // lands between +6.0 s and +6.5 s; the pause's IPC timeout at +6.6 s):
      // the respawn queues behind the pause and, today, spawns the replacement
      // playing with the pause intent still set. Not decided behaviour, only
      // the driver; revisit this if a stall respawn ever reads the intent.
      const held = first.hold(['set_property', 'pause'])
      const paused = pausePlayback()
      await held.received
      await advance(lastAdvanceAt + 6_550 - Date.now(), { stepMs: 50 })
      expect(first.signals).toEqual([])
      held.release()
      await expect(drive(paused)).resolves.toMatchObject({ state: 'paused' })
      await advanceUntil(() => fakeMpv.children.length === 2, { stepMs: 100, maxMs: 5_000 })
      await flushIo()
      expect(first.signals).toEqual(['SIGTERM'])
      const second = fakeMpv.latest()
      expect(second.properties.pause).toBe(false)
      expect(getState().state).toBe('playing')

      expect((await drive(app.inject({ method: 'POST', url: '/output/zone', payload: { zone: 'living_room' } }))).statusCode).toBe(200)
      await flushIo()
      const moved = fakeMpv.latest()
      expect(moved).not.toBe(second)
      expect(device(moved)).toBe('pipewire/living_room')
      expect(second.signals).toEqual(['SIGTERM'])
      expect(moved.properties.pause).not.toBe(true)
      expect(moved.arg('--ao')).not.toBe('null')
      expect(getState().state).toBe('playing')
      await drive(stopPlayback())
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('the living-room reachability fallback while paused', () => {
  // spec: speaker-zones/a-living-room-drop-while-paused-falls-back-to-the-kitchen-paused
  it('respawns the paused content on the kitchen sink, still paused, near its position; /unpause resumes it in place', async () => {
    await playAt(EPISODE, 200)
    await post('/output/zone', { zone: 'living_room' })
    const onLivingRoom = await nextPlaying(2)
    onLivingRoom.tickPlaybackTime(45)
    await flushIo()
    await pause(onLivingRoom)

    sidecarReachable = false
    await waitUntil(() => sessions.includes('stop'))
    const back = respawnedPaused(onLivingRoom, 'kitchen')
    expect(back.url).toBe(EPISODE.url)
    expect(back.arg('--start')).toBe('45')
    await loadLiveChildren()

    expect(await getZone()).toEqual({ zone: 'kitchen', preference: 'living_room', active: true })
    expect(audible()).toEqual([])
    expect(await state()).toMatchObject({ state: 'paused', title: 'Episode 1' })

    await unpauseAndPlay(back)
    expect(device(back)).toBe('pipewire/kitchen')
    expect(resolver.resolveContent).not.toHaveBeenCalled()
  })
})
