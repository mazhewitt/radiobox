/**
 * Speaker-zone routing of playing content, pinned through the public surface
 * against a fake mpv serving real IPC (tests/support/fakeMpv.ts): a zone
 * switch while playing respawns mpv on the new sink (on-demand at its
 * position, live at the live edge), an unreachable living room refuses the
 * switch, the reachability monitor falls content back to the kitchen, the
 * /state and /output/zone fields afterwards, and the null-audio no-op.
 *
 * Programme step 1 (.scratch/architecture-debt-survey/07-…, "Step 1 — test
 * harness"): the refactor units must leave this file byte-for-byte unchanged,
 * so it drives only the HTTP routes (registerPlayRoute, which also registers
 * the zone routes), the Player's exported functions and init* config. The
 * composition-root wiring index.ts does (the reroute injected into zone state,
 * the PipeWire controller, the reachability monitor) comes from
 * tests/support/playerWiring.ts. Only external boundaries are faked: mpv
 * (node:child_process spawn), the PipeWire CLIs (node:child_process exec:
 * pw-dump / pactl) and the AirPlay sidecar's HTTP API (global fetch).
 *
 * Deliberately NOT pinned here (step 2 changes them — see
 * openspec/changes/resolver-playback-pause-and-respawn-fixes/proposal.md):
 * a reroute while paused (row G), a reroute inside a stall episode (row D),
 * the transient /state between the old mpv's kill and the new spawn (row D),
 * and reroute/respawn collisions (row E).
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
      else cb?.(Object.assign(new Error(`exec ${cmd}: not faked (zone.test)`), { code: 127 }), '', '')
    })
    return { on: () => {} }
  }
  return { exec }
})

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig, { exec: pw.exec })))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import Fastify, { type FastifyInstance } from 'fastify'
import { fakeMpv, flushIo, waitUntil, type FakeMpvChild } from '../../support/fakeMpv.js'
import { wirePlayer, type PlayerWiring } from '../../support/playerWiring.js'
import {
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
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

// ── The AirPlay sidecar, faked at its HTTP boundary ─────────────────────────

const SIDECAR = 'http://127.0.0.1:8730'
let sidecarReachable = true
/** Ordered log of sidecar session calls and mpv spawns (by audio device). */
let timeline: string[] = []
/** When set, the sidecar's answer to a session start waits until the test releases it. */
let holdSessionStart: { promise: Promise<void>; release: () => void } | null = null

function holdNextSessionStart(): () => void {
  let release!: () => void
  const promise = new Promise<void>((resolve) => { release = resolve })
  holdSessionStart = { promise, release }
  return release
}

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } })
}

async function fakeFetch(input: string | URL | Request, init?: RequestInit): Promise<Response> {
  const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url
  if (url === `${SIDECAR}/status`) return json({ reachable: sidecarReachable, volume_percent: 30 })
  if (url === `${SIDECAR}/session`) {
    const { action } = JSON.parse(String(init?.body)) as { action: string }
    timeline.push(`session:${action}`)
    if (action === 'start' && holdSessionStart) await holdSessionStart.promise
    return json({ streaming: action === 'start' })
  }
  throw new Error(`zone.test: unexpected fetch ${url}`)
}

// ── Harness wiring ───────────────────────────────────────────────────────────

let app: FastifyInstance
let wiring: PlayerWiring | null = null
let zoneDir: string
let zoneFile = 0

const resolver = {
  resolveContent: vi.fn(async () => { throw new Error('zone.test: resolveContent not expected') }),
  searchAudio: vi.fn(async () => { throw new Error('zone.test: searchAudio not expected') }),
} as unknown as Resolver

/** Wire the Player as index.ts does for `audioOut`, with a fast reachability monitor. */
async function wire(audioOut: string, extra: Partial<Parameters<typeof wirePlayer>[0]> = {}): Promise<void> {
  wiring?.unwire()
  wiring = await wirePlayer({
    audioOut,
    zoneStatePath: join(zoneDir, `zone-${++zoneFile}.json`),
    livingRoomMonitorIntervalMs: 20,
    ...extra,
  })
}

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

async function postZone(zone: string) {
  const res = await app.inject({ method: 'POST', url: '/output/zone', payload: { zone } })
  return { status: res.statusCode, body: res.json() }
}

async function getZone() {
  return (await app.inject({ method: 'GET', url: '/output/zone' })).json()
}

async function state(): Promise<Record<string, unknown>> {
  const res = await app.inject({ method: 'GET', url: '/state' })
  expect(res.statusCode).toBe(200)
  return res.json()
}

beforeAll(async () => {
  zoneDir = mkdtempSync(join(tmpdir(), 'zone-behaviour-'))
  app = Fastify()
  registerPlayRoute(app, { resolver })
  await app.ready()
  initMpvIpcSocketPath(fakeMpv.socketPath)
})

beforeEach(async () => {
  sidecarReachable = true
  timeline = []
  holdSessionStart = null
  vi.stubGlobal('fetch', vi.fn(fakeFetch))
  fakeMpv.onSpawn((child) => { timeline.push(`spawn:${String(device(child))}`) })
  await wire('pipewire')
})

afterEach(async () => {
  wiring?.unwire()
  wiring = null
  await stopPlayback()
  vi.unstubAllGlobals()
  fakeMpv.reset()
})

afterAll(() => {
  rmSync(zoneDir, { recursive: true, force: true })
})

// ── Tests ────────────────────────────────────────────────────────────────────

describe('zone switch while on-demand content is playing', () => {
  // spec: speaker-zones/switch-an-in-flight-bbc-episode-keeps-its-position
  it('respawns mpv on the living-room sink at the current position, after opening the AirPlay session', async () => {
    const first = await playAt(EPISODE, 125.7)
    expect(device(first)).toBe('pipewire/kitchen')
    expect(first.hasArg('--start')).toBe(false)

    // Hold the sidecar's answer to the session start: no respawn may happen until
    // the sidecar is reading the FIFO.
    const release = holdNextSessionStart()
    const pending = postZone('living_room')
    await waitUntil(() => timeline.includes('session:start'))
    await flushIo()
    await new Promise((resolve) => setTimeout(resolve, 500))
    expect(fakeMpv.children).toHaveLength(1)
    release()
    const res = await pending

    expect(res).toEqual({ status: 200, body: { ok: true, zone: 'living_room' } })
    expect(fakeMpv.children).toHaveLength(2)
    const second = fakeMpv.latest()
    expect(first.signals).toEqual(['SIGTERM'])
    expect(first.exited).toBe(true)
    expect(device(second)).toBe('pipewire/living_room')
    expect(second.arg('--start')).toBe('125')
    expect(second.url).toBe(EPISODE.url)
    // The sidecar is reading the FIFO before the new mpv writes to it.
    expect(timeline).toEqual(['spawn:pipewire/kitchen', 'session:start', 'spawn:pipewire/living_room'])
  })

  // spec: speaker-zones/switch-in-flight-playback-to-the-living-room
  // spec: speaker-zones/switch-an-in-flight-bbc-episode-keeps-its-position
  it('/state carries the same item playing afterwards; /output/zone reports the new zone and preference', async () => {
    await playAt(EPISODE, 125.7)

    await postZone('living_room')
    const second = await nextPlaying(2)
    second.tickPlaybackTime(3)
    await flushIo()

    expect(await state()).toEqual({
      state: 'playing',
      title: 'Episode 1',
      source: 'tier1',
      startedAt: expect.any(String),
      mediaTime: 3,
      programme_id: 'b006qshd',
      episode_pid: 'p0episode1',
    })
    expect(await getZone()).toEqual({ zone: 'living_room', preference: 'living_room', active: true })
  })

  // spec: speaker-zones/switching-back-to-the-kitchen-restores-the-onkyo-s-input-and-powers-it-off
  it('switching back to the kitchen respawns there at the position, then closes the AirPlay session', async () => {
    await playAt(EPISODE, 60)
    await postZone('living_room')
    const onLivingRoom = await nextPlaying(2)
    onLivingRoom.tickPlaybackTime(30)
    await flushIo()

    const res = await postZone('kitchen')

    expect(res.body).toEqual({ ok: true, zone: 'kitchen' })
    expect(fakeMpv.children).toHaveLength(3)
    const third = fakeMpv.latest()
    expect(onLivingRoom.signals).toEqual(['SIGTERM'])
    expect(device(third)).toBe('pipewire/kitchen')
    expect(third.arg('--start')).toBe('30')
    expect(timeline.slice(-2)).toEqual(['spawn:pipewire/kitchen', 'session:stop'])
    expect(await getZone()).toEqual({ zone: 'kitchen', preference: 'kitchen', active: true })
  })
})

describe('zone switch while live radio is playing', () => {
  // spec: speaker-zones/switch-in-flight-playback-to-the-living-room
  it('respawns the live stream on the new sink at the live edge (no --start)', async () => {
    const first = await playAt(LIVE, 300)
    expect(device(first)).toBe('pipewire/kitchen')

    const res = await postZone('living_room')

    expect(res.body).toEqual({ ok: true, zone: 'living_room' })
    expect(fakeMpv.children).toHaveLength(2)
    const second = fakeMpv.latest()
    expect(first.signals).toEqual(['SIGTERM'])
    expect(device(second)).toBe('pipewire/living_room')
    expect(second.url).toBe(LIVE.url)
    expect(second.hasArg('--start')).toBe(false)

    await nextPlaying(2)
    expect(await state()).toMatchObject({ state: 'playing', title: 'BBC Radio 4', source: 'tier2', stationId: 'bbc_radio_fourfm' })
    expect(await state()).not.toHaveProperty('programme_id')
  })
})

describe('zone switch to an unreachable living room', () => {
  // spec: speaker-zones/switch-to-living-room-fails-when-the-onkyo-is-unreachable
  it('answers 503 zone_unreachable and leaves content playing on the kitchen, unrespawned', async () => {
    const first = await playAt(EPISODE, 90)
    sidecarReachable = false

    const res = await postZone('living_room')

    expect(res).toEqual({
      status: 503,
      body: { ok: false, zone: 'kitchen', error: { kind: 'zone_unreachable', message: 'cannot reach the living room speaker' } },
    })
    expect(fakeMpv.children).toHaveLength(1)
    expect(first.signals).toEqual([])
    expect(timeline).toEqual(['spawn:pipewire/kitchen'])
    expect((await state()).state).toBe('playing')
    expect(await getZone()).toEqual({ zone: 'kitchen', preference: 'kitchen', active: true })
  })
})

describe('living-room reachability fallback while playing', () => {
  // spec: speaker-zones/mid-stream-airplay-disconnect-falls-back-to-kitchen
  it('respawns on the kitchen sink at the position when the receiver drops, keeping the living_room preference', async () => {
    await playAt(EPISODE, 200)
    await postZone('living_room')
    const onLivingRoom = await nextPlaying(2)
    onLivingRoom.tickPlaybackTime(45)
    await flushIo()

    sidecarReachable = false
    await waitUntil(() => fakeMpv.children.length === 3 && timeline.includes('session:stop'))

    const third = fakeMpv.latest()
    expect(onLivingRoom.signals).toEqual(['SIGTERM'])
    expect(device(third)).toBe('pipewire/kitchen')
    expect(third.arg('--start')).toBe('45')
    expect(timeline.slice(-2)).toEqual(['spawn:pipewire/kitchen', 'session:stop'])

    await nextPlaying(3)
    expect(await state()).toMatchObject({ state: 'playing', title: 'Episode 1', programme_id: 'b006qshd' })
    expect(await getZone()).toEqual({ zone: 'kitchen', preference: 'living_room', active: true })
  })
})

describe('null audio (RADIOBOX_AUDIO_OUT=null)', () => {
  it('as index.ts wires it (no PipeWire controller): a switch answers pipewire_unavailable and leaves content as it was', async () => {
    await wire('null')
    await startPlayback(EPISODE)
    const before = await state()
    expect(before.state).toBe('playing')

    expect(await postZone('living_room')).toEqual({
      status: 503,
      body: { ok: false, zone: 'kitchen', error: { kind: 'pipewire_unavailable', message: 'audio engine unavailable' } },
    })
    expect(await state()).toEqual(before)
    expect(fakeMpv.children).toEqual([])
    expect(timeline).toEqual([])
  })

  it('with a PipeWire controller wired anyway, the reroute is a no-op: no mpv, /state untouched', async () => {
    // Null audio never spawns mpv, so there is no process to replace: this pins
    // the no-op as a whole, not which check inside the reroute produces it. The
    // "not on PipeWire" check alone is only observable with a live mpv off
    // PipeWire — core.test.ts's duck tests (audio-out `alsa` + a controller).
    const sessions: string[] = []
    await wire('null', {
      controller: {
        listAvailableZones: async () => ['kitchen', 'living_room'],
        isZoneReachable: async () => true,
      },
      airplaySession: async (action) => { sessions.push(action) },
    })
    await startPlayback(EPISODE)
    const before = await state()
    expect(before.state).toBe('playing')
    // Let the clock move so a re-started item would carry a new startedAt.
    await new Promise((resolve) => setTimeout(resolve, 5))

    expect(await postZone('living_room')).toEqual({ status: 200, body: { ok: true, zone: 'living_room' } })

    expect(await state()).toEqual(before)
    expect(fakeMpv.children).toEqual([])
    expect(await getZone()).toEqual({ zone: 'living_room', preference: 'living_room', active: true })
  })
})
