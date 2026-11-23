/**
 * Row E of openspec/changes/resolver-playback-pause-and-respawn-fixes: the
 * resolver's mpv replacements collide. `live-radio` ADDED requirement "A newer
 * mpv replacement supersedes an older one".
 *
 * The resolver replaces mpv on several paths, each with its own marker: the
 * watchdog respawn (in flight), a booked backoff respawn, the live-shim swaps
 * (the /seek swaps, the automatic swap and its EOF retry), and the zone
 * reroute (no marker). The candidate collisions (task 5.1) are a swap while a
 * backoff respawn is booked, and a zone reroute while a watchdog respawn is in
 * flight or booked. The assertion is at most one replacement per cause, and no
 * older replacement killing (or swallowing the failure of) a fresher one.
 *
 * The automatic shim → live swap and its EOF retry cannot start while a
 * respawn is booked: a booking leaves `/state` at `loading` (mpv gone), and
 * both need `playing` (or `paused` for the EOF retry) with a live mpv
 * (`liveShimReopen.ts` maybeTriggerLiveShimReopen, `mpvEvents.ts`
 * handleEofReached), so they are not driven here.
 *
 * Public surface only (ADR 0001 step 1): the HTTP routes (registerPlayRoute,
 * which also registers /seek and the zone routes), the Player's exported
 * functions and the composition-root wiring in tests/support/playerWiring.ts,
 * against the fake mpv. The PipeWire controller and the AirPlay session are
 * injected at the wiring's external boundary.
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, advance, advanceUntil, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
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

const LIVE: ContentRef = {
  url: 'https://media.example.invalid/hls/uk/bbc_radio_fourfm.m3u8',
  title: 'Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
  cookieRequired: false,
}

// ── Span capture (serialised stderr JSON lines, as the log shipper reads them) ──

let stderrLines: string[] = []

interface Span {
  stage: string
  attrs: Record<string, unknown>
}

function respawns(): Span[] {
  const out: Span[] = []
  for (const line of stderrLines) {
    try {
      const o = JSON.parse(line)
      if (o && o.stage === 'resolver.mpv.respawn' && o.attrs?.reason !== 'playback_stalled_repeatedly') out.push(o as Span)
    } catch { /* not a span */ }
  }
  return out
}

// ── Harness wiring ───────────────────────────────────────────────────────────

let app: FastifyInstance
let wiring: PlayerWiring | null = null
let zoneDir: string
let zoneFile = 0
let sessions: string[] = []
// How long the AirPlay sidecar takes to start a session (it powers the
// receiver on and switches its input first).
let airplayStartMs = 0
// How long the pactl move of the pulse content streams takes (0: no mover).
let moveStreamsMs = 0

const resolver = {
  resolveContent: vi.fn(async () => { throw new Error('rowE: resolveContent not expected') }),
  searchAudio: vi.fn(async () => { throw new Error('rowE: searchAudio not expected') }),
} as unknown as Resolver

/** Wire the Player on PipeWire, as index.ts does, with both zones reachable. */
async function wirePipewire(): Promise<void> {
  wiring = await wirePlayer({
    audioOut: 'pipewire',
    zoneStatePath: join(zoneDir, `zone-${++zoneFile}.json`),
    controller: {
      listAvailableZones: async () => ['kitchen', 'living_room'],
      isZoneReachable: async () => true,
      moveContentStreamsToZone: async () => {
        if (moveStreamsMs > 0) await new Promise<void>((resolve) => setTimeout(resolve, moveStreamsMs))
      },
    },
    airplaySession: async (action) => {
      sessions.push(action)
      if (action === 'start' && airplayStartMs > 0) {
        await new Promise<void>((resolve) => setTimeout(resolve, airplayStartMs))
      }
    },
    livingRoomMonitorIntervalMs: 1_000,
  })
}

const device = (child: FakeMpvChild): string | true | undefined => child.arg('--audio-device')
const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

function postZone(zone: string) {
  return app.inject({ method: 'POST', url: '/output/zone', payload: { zone } })
}

function seek(body: Record<string, unknown>) {
  return drive(app.inject({ method: 'POST', url: '/seek', payload: body }), { stepMs: 100 })
}

async function playPlaying(ref: ContentRef): Promise<FakeMpvChild> {
  await drive(startPlayback(ref))
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

/** Three healthy seconds of playback, then frozen: the watchdog's stall window starts. */
async function beginStall(child: FakeMpvChild): Promise<void> {
  for (let i = 0; i < 3; i++) {
    child.tickPlaybackTime(1)
    await advance(1_000, { stepMs: 100 })
  }
}

/** Stall `child` until the watchdog respawns it (the `count`-th respawn); returns the respawned mpv. */
async function stallUntilRespawn(child: FakeMpvChild, count: number): Promise<FakeMpvChild> {
  await beginStall(child)
  await advanceUntil(() => respawns().length === count, { stepMs: 100, maxMs: 10_000 })
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

/** Keep `child` healthy for `seconds`, so no fresh stall muddies the count. */
async function healthy(child: FakeMpvChild, seconds: number): Promise<void> {
  for (let i = 0; i < seconds; i++) {
    child.tickPlaybackTime(1)
    await advance(1_000, { stepMs: 100 })
  }
}

beforeAll(async () => {
  zoneDir = mkdtempSync(join(tmpdir(), 'rowE-behaviour-'))
  initMpvIpcSocketPath(fakeMpv.socketPath)
  app = Fastify()
  registerPlayRoute(app, { resolver })
  await app.ready()
})

afterAll(async () => {
  await app.close()
  rmSync(zoneDir, { recursive: true, force: true })
})

beforeEach(() => {
  sessions = []
  airplayStartMs = 0
  moveStreamsMs = 0
  stderrLines = []
  vi.spyOn(process.stderr, 'write').mockImplementation((chunk: string | Uint8Array) => {
    stderrLines.push(...String(chunk).split('\n').filter((l) => l.length > 0))
    return true
  })
})

afterEach(async () => {
  wiring?.unwire()
  wiring = null
  await drive(stopPlayback())
  vi.useRealTimers()
  vi.restoreAllMocks()
  fakeMpv.reset()
})

describe('row E: a seek swap while a backoff respawn is booked supersedes the booking', () => {
  // spec: live-radio/a-seek-while-a-backoff-respawn-is-booked-supersedes-the-booking
  it('a rewind from live: the booked respawn does not replace the rewound stream, and the rewound mpv exiting is not swallowed', async () => {
    useFakeClock()
    await wirePipewire()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', 21_600)
    })
    // The stall episode opens, the respawned mpv exits: a backoff respawn is
    // booked 5 s after the first respawn, and /state is `loading`.
    const second = await stallUntilRespawn(await playPlaying(LIVE), 1)
    second.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')

    const res = await seek({ mode: 'relative_back_from_live', position_s: 600 })
    expect(res.json()).toMatchObject({ ok: true, swapped: true })
    await flushIo()
    const shim = fakeMpv.latest()
    expect(isShim(shim)).toBe(true)
    expect(getState().state).toBe('playing')

    // The rewound stream dies before the booking's due time. Its exit is a
    // failure of the rewound stream, not a duplicate of the booked attempt.
    shim.exit(2)
    await flushIo()
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(3)
    // Not a phantom `playing` with no mpv behind it.
    expect(getState().state).not.toBe('playing')
  })

  // spec: live-radio/a-seek-while-a-backoff-respawn-is-booked-supersedes-the-booking
  it('back to live from the shim: the booked respawn does not replace the live stream, and the live mpv exiting is not swallowed', async () => {
    useFakeClock()
    await wirePipewire()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', 21_600)
    })
    await playPlaying(LIVE)
    expect((await seek({ mode: 'relative_back_from_live', position_s: 600 })).json()).toMatchObject({ ok: true, swapped: true })
    await flushIo()
    const shim = fakeMpv.latest()
    expect(isShim(shim)).toBe(true)

    // A stall episode on the shim; the respawned shim exits and a backoff
    // respawn is booked.
    const shim2 = await stallUntilRespawn(shim, 1)
    expect(isShim(shim2)).toBe(true)
    shim2.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')

    expect((await seek({ mode: 'live_edge' })).json()).toMatchObject({ ok: true, swapped: true })
    await flushIo()
    const master = fakeMpv.latest()
    expect(isShim(master)).toBe(false)
    expect(master.url).toContain('bbc_radio_fourfm')
    expect(getState().state).toBe('playing')

    master.exit(2)
    await flushIo()
    await advance(60_000, { stepMs: 500 })
    expect(fakeMpv.children).toHaveLength(4)
    expect(getState().state).not.toBe('playing')
  })

  it('a healthy rewound stream outlives the booking: the booked respawn never replaces it', async () => {
    useFakeClock()
    await wirePipewire()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    fakeMpv.onSpawn((c) => {
      if (isShim(c)) c.setProperty('duration', 21_600)
    })
    const second = await stallUntilRespawn(await playPlaying(LIVE), 1)
    second.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')

    expect((await seek({ mode: 'relative_back_from_live', position_s: 600 })).json()).toMatchObject({ ok: true, swapped: true })
    await flushIo()
    const shim = fakeMpv.latest()
    await healthy(shim, 20)
    expect(shim.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(3)
    expect(respawns()).toHaveLength(1)
    expect(getState().state).toBe('playing')
  })
})

describe('row E: a zone reroute and a watchdog respawn replace mpv once between them', () => {
  // spec: live-radio/a-stall-confirmed-during-a-zone-switch-does-not-replace-the-rerouted-stream
  it('a stall confirmed while a zone switch waits for the AirPlay session does not replace the rerouted stream', async () => {
    useFakeClock()
    await wirePipewire()
    airplayStartMs = 8_000
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)
    expect(device(first)).toBe('pipewire/kitchen')

    // The stream freezes; the zone switch holds the playback queue while the
    // sidecar starts its session, and the watchdog confirms the stall then.
    await beginStall(first)
    const res = await drive(postZone('living_room'), { stepMs: 100 })
    expect(res.json()).toEqual({ ok: true, zone: 'living_room' })
    await flushIo()

    // One replacement, on the new zone. The respawn decided for the frozen
    // kitchen mpv is void once the reroute has replaced it.
    expect(first.signals).toEqual(['SIGTERM'])
    const rerouted = fakeMpv.children[1]
    expect(device(rerouted)).toBe('pipewire/living_room')
    await healthy(rerouted, 10)
    expect(rerouted.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(2)
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })
  })

  // spec: live-radio/a-superseded-respawn-is-not-counted
  it('a stall confirmed during a zone switch, then the rerouted stream stays frozen: the first respawn span is consecutive 1', async () => {
    useFakeClock()
    await wirePipewire()
    airplayStartMs = 8_000
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)
    await beginStall(first)
    expect((await drive(postZone('living_room'), { stepMs: 100 })).json()).toEqual({ ok: true, zone: 'living_room' })
    await flushIo()
    const rerouted = fakeMpv.children[1]
    expect(device(rerouted)).toBe('pipewire/living_room')
    expect(respawns()).toHaveLength(0)

    // The superseded respawn never ran and emitted no span, so it does not
    // count: the rerouted stream's own stall is the first respawn.
    await advanceUntil(() => respawns().length === 1, { stepMs: 100, maxMs: 20_000 })
    await flushIo()
    expect(respawns()[0].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
    expect(rerouted.signals).toEqual(['SIGTERM'])
    expect(device(fakeMpv.latest())).toBe('pipewire/living_room')
  })

  // spec: live-radio/a-superseded-respawn-is-not-counted
  it('a stall respawn confirmed during a zone switch after an earlier respawn, then the rerouted stream stays frozen: the next span is one higher than the last span', async () => {
    useFakeClock()
    await wirePipewire()
    airplayStartMs = 8_000
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    // One respawn already emitted in this stall episode.
    const second = await stallUntilRespawn(await playPlaying(LIVE), 1)
    expect(respawns()[0].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })

    // The respawned stream never advances (the episode stays open); the zone
    // switch holds the queue while the watchdog decides the episode's next
    // respawn, which never runs.
    expect((await drive(postZone('living_room'), { stepMs: 100 })).json()).toEqual({ ok: true, zone: 'living_room' })
    await flushIo()
    const rerouted = fakeMpv.latest()
    expect(device(rerouted)).toBe('pipewire/living_room')
    expect(second.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(3)
    expect(respawns()).toHaveLength(1)

    // The rerouted stream stalls: its respawn follows the last span emitted.
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 30_000 })
    await flushIo()
    expect(respawns()[1].attrs).toMatchObject({ reason: 'stall', consecutive: 2 })
    expect(rerouted.signals).toEqual(['SIGTERM'])
  })

  // spec: live-radio/a-rerouted-stream-that-dies-during-the-zone-switch-is-still-recovered
  it('a stall confirmed during a zone switch, then the rerouted mpv dies while the switch finishes: the queued respawn still recovers playback', async () => {
    useFakeClock()
    await wirePipewire()
    airplayStartMs = 8_000
    moveStreamsMs = 2_000
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    // The rerouted living-room mpv loses the audio-init race: exit code 2 after 500 ms.
    let failedOnce = false
    fakeMpv.onSpawn((c) => {
      if (device(c) === 'pipewire/living_room' && !failedOnce) {
        failedOnce = true
        setTimeout(() => c.exit(2), 500)
      }
    })
    const first = await playPlaying(LIVE)
    await beginStall(first)
    expect((await drive(postZone('living_room'), { stepMs: 100 })).json()).toEqual({ ok: true, zone: 'living_room' })
    await flushIo()
    const rerouted = fakeMpv.children[1]
    expect(device(rerouted)).toBe('pipewire/living_room')
    expect(rerouted.exitCode).toBe(2)

    // The respawn decided for the frozen kitchen mpv is not void: the mpv that
    // replaced it is dead, so it is the one replacement that recovers.
    await advanceUntil(() => fakeMpv.children.length === 3, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    const third = fakeMpv.latest()
    expect(device(third)).toBe('pipewire/living_room')
    expect(respawns()).toHaveLength(1)
    expect(respawns()[0].attrs).toMatchObject({ reason: 'stall', consecutive: 1 })
    await healthy(third, 10)
    expect(third.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(3)
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })
  })

  it('a stop queued during a zone switch voids a stall respawn confirmed behind it', async () => {
    useFakeClock()
    await wirePipewire()
    airplayStartMs = 8_000
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)
    await beginStall(first)
    // The switch holds the queue; the stop queues behind it, and the watchdog
    // confirms the stall (still `playing`) before either runs.
    const zone = postZone('living_room')
    await advance(1_000, { stepMs: 100 })
    const stop = stopPlayback()
    await drive(Promise.all([zone, stop]), { stepMs: 100 })
    await advance(10_000, { stepMs: 100 })
    expect(fakeMpv.children).toHaveLength(2)
    expect(fakeMpv.children.every((c) => c.exitCode !== null || c.signals.length > 0)).toBe(true)
    expect(respawns()).toHaveLength(0)
    expect(getState().state).toBe('idle')
  })

  it('a zone switch queued behind an in-flight watchdog respawn still moves the stream to the new zone', async () => {
    useFakeClock()
    await wirePipewire()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)

    // The watchdog respawn has killed the frozen mpv and is settling.
    await beginStall(first)
    await advanceUntil(() => first.signals.length === 1, { stepMs: 100, maxMs: 10_000 })
    const res = await drive(postZone('living_room'), { stepMs: 100 })
    expect(res.json()).toEqual({ ok: true, zone: 'living_room' })
    await flushIo()

    // The respawn lands on the kitchen first; the switch then moves it.
    expect(respawns()).toHaveLength(1)
    expect(fakeMpv.children).toHaveLength(3)
    expect(device(fakeMpv.children[1])).toBe('pipewire/kitchen')
    const moved = fakeMpv.latest()
    expect(device(moved)).toBe('pipewire/living_room')
    await healthy(moved, 10)
    expect(moved.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(3)
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })
  })

  // spec: live-radio/a-zone-switch-while-a-backoff-respawn-is-booked-replaces-mpv-once
  it('a zone switch while a backoff respawn is booked (mpv gone): the booked respawn is the one replacement, on the new zone', async () => {
    useFakeClock()
    await wirePipewire()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const second = await stallUntilRespawn(await playPlaying(LIVE), 1)
    second.exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')

    expect((await drive(postZone('living_room'), { stepMs: 100 })).json()).toEqual({ ok: true, zone: 'living_room' })
    await flushIo()
    expect(fakeMpv.children).toHaveLength(2)

    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(respawns()[1].attrs).toMatchObject({ reason: 'exited', consecutive: 2 })
    const third = fakeMpv.latest()
    expect(device(third)).toBe('pipewire/living_room')
    await healthy(third, 10)
    expect(third.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(3)
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })
  })

  // spec: live-radio/a-superseded-respawn-is-not-counted
  // spec: live-radio/a-zone-switch-while-a-backoff-respawn-is-booked-replaces-mpv-once
  it('a zone switch while a backoff respawn is booked by an end of stream (mpv not yet exited): the booked respawn does not replace the rerouted stream', async () => {
    useFakeClock()
    await wirePipewire()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const second = await stallUntilRespawn(await playPlaying(LIVE), 1)
    // mpv runs with --idle=once: the end of stream books the respawn before
    // the old mpv exits. The zone switch lands in between.
    second.emitProperty('eof-reached', true)
    await flushIo()
    expect(getState().state).toBe('loading')

    expect((await drive(postZone('living_room'), { stepMs: 100 })).json()).toEqual({ ok: true, zone: 'living_room' })
    await flushIo()
    expect(second.signals).toEqual(['SIGTERM'])
    const rerouted = fakeMpv.latest()
    expect(device(rerouted)).toBe('pipewire/living_room')

    // Past the booking's due time (5 s after the first respawn), while the
    // rerouted stream has not advanced yet (still buffering): the booking does
    // not replace it.
    await advance(5_500, { stepMs: 100 })
    expect(rerouted.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(3)
    expect(respawns()).toHaveLength(1)
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })

    // Stall recovery stays armed on it: if it never advances, the watchdog
    // respawns it (as a stall), on the new zone.
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 20_000 })
    await flushIo()
    // The cancelled booking never ran, so it is not counted: the span follows
    // the last one emitted (latency-observability "Backoff respawns each emit a span").
    expect(respawns()[1].attrs).toMatchObject({ reason: 'stall', consecutive: 2 })
    expect(rerouted.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(4)
    expect(device(fakeMpv.latest())).toBe('pipewire/living_room')
  })
})
