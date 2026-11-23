/**
 * Core playback lifecycle, pinned through the public surface against a fake
 * mpv serving real IPC on a unix socket (tests/support/fakeMpv.ts): /play →
 * loading → playing and the /state fields, pause/unpause IPC, stop → idle,
 * duck/restore percent math (incl. the living_room no-op), and the null-audio
 * path.
 *
 * Programme step 1 (.scratch/architecture-debt-survey/07-…, "Step 1 — test
 * harness"): the refactor units must leave this file byte-for-byte unchanged,
 * so it drives only the HTTP routes (registerPlayRoute, which also registers
 * the volume, zone and seek routes), the Player's exported functions and init*
 * config. Only process/timer boundaries are mocked — never a resolver module.
 * The zone wiring index.ts does comes from tests/support/playerWiring.ts.
 * Covers the assertions of tests/unit/duckZone.test.ts.
 *
 * Deliberately NOT pinned here (step 2 changes them — see
 * openspec/changes/resolver-playback-pause-and-respawn-fixes/proposal.md):
 * the transient /state while an intentional kill's exit is delivered (row D:
 * stop pins only the end state), a pause from `loading` (row A), and a duck
 * across an mpv replacement (row C). The duck tests therefore run on
 * audio-out `alsa` with a fake PipeWire controller passed in (index.ts wires a
 * controller only on `pipewire`): zone switches succeed, but the reroute —
 * wired as index.ts wires it — does not respawn mpv off PipeWire, so the duck
 * bookkeeping is pinned across a zone change without an mpv replacement. The
 * zone reroute itself, and the null-audio reroute, are pinned in zone.test.ts.
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import Fastify, { type FastifyInstance } from 'fastify'
import { fakeMpv, useFakeClock, advance, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initPlaybackDevice,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  restorePlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerPlayRoute } from '../../../src/playRoute.js'
import { wirePlayer, type PlayerWiring, type PlayerWiringOptions } from '../../support/playerWiring.js'
import type { Resolver } from '../../../src/resolver/index.js'
import type { Resolved } from '../../../src/types.js'

const EPISODE: ContentRef = {
  url: 'https://media.example.invalid/podcasts/more-or-less-ep.mp3',
  title: 'More or Less: Averages',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
  programmeId: 'b006qshd',
  episodePid: 'p0core001',
}

const ON_DEMAND_RESOLVED: Resolved = {
  tier: 'tier1',
  title: 'More or Less: Averages',
  stream_url: 'https://media.example.invalid/podcasts/more-or-less-ep.mp3',
  programme_id: 'b006qshd',
  episode_pid: 'p0core001',
}

const LIVE_RESOLVED: Resolved = {
  tier: 'tier2',
  title: 'BBC Radio 4',
  stream_url: 'https://live.example.invalid/bbc_radio_fourfm/master.m3u8',
  // A live resolution that happens to carry a programme id: /play drops it.
  programme_id: 'b0live999',
}

// ── Harness wiring ───────────────────────────────────────────────────────────

let app: FastifyInstance
let resolved: Resolved = ON_DEMAND_RESOLVED
let zoneDir: string
let zoneFile = 0
let wiring: PlayerWiring | null = null

const resolver = {
  resolveContent: vi.fn(async () => resolved),
  searchAudio: vi.fn(async () => { throw new Error('core.test: searchAudio not expected') }),
} as unknown as Resolver

function controller(): NonNullable<PlayerWiringOptions['controller']> {
  return {
    listAvailableZones: async () => ['kitchen', 'living_room'],
    isZoneReachable: async () => true,
  }
}

/** The Player wired as index.ts does for `audioOut`, optionally with a fake PipeWire controller and AirPlay session. */
async function wire(audioOut: string, zones?: { controller: PlayerWiringOptions['controller'] }): Promise<void> {
  wiring?.unwire()
  wiring = await wirePlayer({
    audioOut,
    zoneStatePath: join(zoneDir, `zone-${++zoneFile}.json`),
    ...(zones ? { controller: zones.controller, airplaySession: async () => {} } : {}),
  })
}

async function post(url: string, payload?: Record<string, unknown>) {
  const res = await app.inject({ method: 'POST', url, ...(payload === undefined ? {} : { payload }) })
  return { status: res.statusCode, body: res.json() }
}

async function state(): Promise<Record<string, unknown>> {
  const res = await app.inject({ method: 'GET', url: '/state' })
  expect(res.statusCode).toBe(200)
  return res.json()
}

/** Start `ref` through the Player and bring its mpv to `playing`. */
async function playing(ref: ContentRef = EPISODE): Promise<FakeMpvChild> {
  await drive(startPlayback(ref))
  const child = fakeMpv.latest()
  await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
  await flushIo()
  child.play()
  await flushIo()
  expect(getState().state).toBe('playing')
  return child
}

/** Commands the child received from index `from` on, as `command` arrays. */
function commandsSince(child: FakeMpvChild, from: number): unknown[][] {
  return child.commands.slice(from).map((c) => c.command as unknown[])
}

/**
 * Serve an in-flight /play the way a real mpv would: once the spawned mpv is
 * subscribed (still `loading`), run `atLoading`, then report playing and
 * advance playback-time 1 s per 100 ms of fake clock until /play answers.
 */
async function servePlay<T>(
  pending: Promise<T>,
  atLoading: (child: FakeMpvChild) => Promise<void> = async () => {},
): Promise<{ result: T; child: FakeMpvChild }> {
  let done = false
  const tracked = pending.then((v) => { done = true; return v })
  const child = await fakeMpv.waitForChild(1)
  await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
  await flushIo()
  await atLoading(child)
  child.play()
  while (!done) {
    child.tickPlaybackTime(1)
    await advance(100)
  }
  return { result: await tracked, child }
}

beforeAll(() => {
  zoneDir = mkdtempSync(join(tmpdir(), 'core-zone-'))
  app = Fastify()
  registerPlayRoute(app, { resolver })
  // registerPlayRoute initialises audio-out from the environment; pin it here.
  initAudioOut('alsa')
  initPlaybackDevice(undefined)
  initMpvIpcSocketPath(fakeMpv.socketPath)
})

beforeEach(async () => {
  resolved = ON_DEMAND_RESOLVED
  await wire('alsa')
})

afterAll(() => {
  rmSync(zoneDir, { recursive: true, force: true })
})

afterEach(async () => {
  wiring?.unwire()
  wiring = null
  await drive(stopPlayback())
  // Balance the volume bookkeeping: with mpv gone, a restore clears any duck.
  await drive(restorePlayback())
  vi.useRealTimers()
  fakeMpv.reset()
  initAudioOut('alsa')
})

// ── /play → loading → playing, and /state ────────────────────────────────────

describe('/play → loading → playing, and the /state fields', () => {
  // spec: content-resolution-service/get-state-reflects-mpv-state-via-json-ipc-observers
  it('on-demand: /state is loading with the item identity, then playing with position and duration', async () => {
    useFakeClock()
    const { result, child } = await servePlay(
      post('/play', { kind: 'audio', name: 'more or less' }),
      async (c) => {
        const loading = await state()
        expect(loading).toEqual({
          state: 'loading',
          title: 'More or Less: Averages',
          source: 'tier1',
          startedAt: expect.any(String),
          programme_id: 'b006qshd',
          episode_pid: 'p0core001',
        })
        expect(new Date(loading.startedAt as string).toISOString()).toBe(loading.startedAt)
        c.emitProperty('duration', 1800)
      },
    )

    expect(child.url).toBe('https://media.example.invalid/podcasts/more-or-less-ep.mp3')
    expect(child.arg('--input-ipc-server')).toBe(fakeMpv.socketPath)
    expect(child.arg('--ao')).toBe('alsa')
    const now = await state()
    expect(result).toEqual({
      status: 200,
      body: {
        state: 'playing',
        title: 'More or Less: Averages',
        source: 'tier1',
        started_at: now.startedAt,
        programme_id: 'b006qshd',
        episode_pid: 'p0core001',
      },
    })
    expect(now).toEqual({
      state: 'playing',
      title: 'More or Less: Averages',
      source: 'tier1',
      startedAt: expect.any(String),
      mediaTime: child.properties['playback-time'],
      duration: 1800,
      programme_id: 'b006qshd',
      episode_pid: 'p0core001',
    })
    expect(typeof now.mediaTime).toBe('number')
  })

  // spec: content-resolution-service/post-play-resolves-and-starts-playback-for-a-live-radio-request
  // spec: content-resolution-service/get-state-reflects-mpv-state-via-json-ipc-observers
  it('live: /state carries the station id and no on-demand identity; unavailable duration is null', async () => {
    useFakeClock()
    resolved = LIVE_RESOLVED
    const { result, child } = await servePlay(
      post('/play', { kind: 'live_radio', name: 'Radio 4' }),
      async (c) => {
        expect(await state()).toEqual({
          state: 'loading',
          title: 'BBC Radio 4',
          source: 'tier2',
          startedAt: expect.any(String),
          stationId: 'bbc_radio_fourfm',
        })
        // mpv reports an unavailable property as a change with no data.
        c.emitEvent({ event: 'property-change', id: c.observedId('duration'), name: 'duration' })
      },
    )

    expect(result.body).toEqual({
      state: 'playing',
      title: 'BBC Radio 4',
      source: 'tier2',
      started_at: expect.any(String),
    })
    expect(await state()).toEqual({
      state: 'playing',
      title: 'BBC Radio 4',
      source: 'tier2',
      startedAt: expect.any(String),
      mediaTime: child.properties['playback-time'],
      duration: null,
      stationId: 'bbc_radio_fourfm',
    })
  })

  // spec: content-resolution-service/get-state-reflects-mpv-state-via-json-ipc-observers
  it('media-title: a URL-derived title is ignored, stream metadata replaces the title', async () => {
    const child = await playing()
    child.emitProperty('media-title', 'more-or-less-ep.mp3')
    await flushIo()
    expect((await state()).title).toBe('More or Less: Averages')

    child.emitProperty('media-title', 'Now playing: Tim Harford')
    await flushIo()
    expect((await state()).title).toBe('Now playing: Tim Harford')
  })
})

// ── pause / unpause ──────────────────────────────────────────────────────────

describe('pause/unpause IPC', () => {
  // spec: audio-duck-on-wake/wake-detection-pauses-active-playback-before-capture
  it.each(['alsa', 'pipewire'])('%s: /pause pauses then releases the device; /unpause restores it then unpauses', async (out) => {
    initAudioOut(out)
    const child = await playing()

    let from = child.commands.length
    const paused = await post('/pause')
    expect(paused).toEqual({ status: 200, body: { state: 'paused', title: 'More or Less: Averages', started_at: expect.any(String) } })
    expect(commandsSince(child, from)).toEqual([
      ['set_property', 'pause', true],
      ['set_property', 'ao', 'null'],
    ])
    expect((await state()).state).toBe('paused')

    from = child.commands.length
    const resumed = await post('/unpause')
    expect(resumed).toEqual({ status: 200, body: { state: 'playing', title: 'More or Less: Averages', started_at: expect.any(String) } })
    expect(commandsSince(child, from)).toEqual([
      ['set_property', 'ao', out],
      ['set_property', 'pause', false],
    ])
    expect((await state()).state).toBe('playing')
    expect(child.exited).toBe(false)
    expect(fakeMpv.children).toHaveLength(1)
  })

  it('/pause while paused and /unpause while playing send no IPC', async () => {
    const child = await playing()
    let from = child.commands.length
    await post('/unpause')
    expect(commandsSince(child, from)).toEqual([])
    expect((await state()).state).toBe('playing')

    await post('/pause')
    from = child.commands.length
    expect((await post('/pause')).body.state).toBe('paused')
    expect(commandsSince(child, from)).toEqual([])
  })
})

// ── stop ─────────────────────────────────────────────────────────────────────

describe('stop → idle', () => {
  it('/stop sends mpv stop, SIGTERMs the child and ends idle, keeping the item on /state', async () => {
    const child = await playing()
    const from = child.commands.length

    const stopped = await post('/stop')

    expect(stopped).toEqual({ status: 200, body: { state: 'idle', title: 'More or Less: Averages', started_at: expect.any(String) } })
    expect(commandsSince(child, from)).toEqual([['stop']])
    expect(child.signals).toEqual(['SIGTERM'])
    expect(child.exited).toBe(true)
    const now = await state()
    expect(now).toMatchObject({ state: 'idle', title: 'More or Less: Averages', source: 'tier1' })
    expect(now).not.toHaveProperty('error')
  })

  it('/stop from paused also stops and kills mpv', async () => {
    const child = await playing()
    await post('/pause')
    const from = child.commands.length
    expect((await post('/stop')).body.state).toBe('idle')
    expect(commandsSince(child, from)).toEqual([['stop']])
    expect(child.exited).toBe(true)
    expect((await state()).state).toBe('idle')
  })
})

// ── duck / restore (retires tests/unit/duckZone.test.ts) ─────────────────────

describe('duck/restore percent math', () => {
  it('-20 dB ducks 100 → 10 and restore returns to 100, both as set_property volume', async () => {
    const child = await playing()

    const ducked = await post('/volume/duck', { delta_db: 20 })
    expect(ducked).toEqual({
      status: 200,
      body: { ducked: true, previous_volume_percent: 100, current_volume_percent: 10, delta_db: 20 },
    })
    expect(child.sent('set_property').filter((c) => c[1] === 'volume')).toEqual([['set_property', 'volume', 10]])
    expect(child.properties.volume).toBe(10)
    // Ducking never pauses mpv.
    expect(child.sent('set_property').filter((c) => c[1] === 'pause')).toEqual([])
    expect((await state()).state).toBe('playing')

    const restored = await post('/volume/restore')
    expect(restored).toEqual({ status: 200, body: { restored: true, current_volume_percent: 100 } })
    expect(child.sent('set_property').filter((c) => c[1] === 'volume')).toEqual([
      ['set_property', 'volume', 10],
      ['set_property', 'volume', 100],
    ])
    expect(child.properties.volume).toBe(100)
  })

  it('delta_db defaults to 20; a second duck scales the PRE-duck level; restore goes back to it', async () => {
    const child = await playing()

    expect((await post('/volume/duck', {})).body).toEqual({
      ducked: true, previous_volume_percent: 100, current_volume_percent: 10, delta_db: 20,
    })
    // -6 dB of the pre-duck 100 (≈ 50), not of the already-ducked 10.
    expect((await post('/volume/duck', { delta_db: 6 })).body).toEqual({
      ducked: true, previous_volume_percent: 10, current_volume_percent: 50, delta_db: 6,
    })
    expect((await post('/volume/restore')).body).toEqual({ restored: true, current_volume_percent: 100 })
    expect(child.sent('set_property').filter((c) => c[1] === 'volume').map((c) => c[2])).toEqual([10, 50, 100])

    // With no duck outstanding, a restore is a no-op.
    expect((await post('/volume/restore')).body).toEqual({
      restored: false, current_volume_percent: 100, reason: 'no_prior_duck',
    })
  })

  it('a non-positive delta_db is rejected without IPC', async () => {
    const child = await playing()
    expect((await post('/volume/duck', { delta_db: 0 })).body).toEqual({
      ducked: false, previous_volume_percent: 100, current_volume_percent: 100, delta_db: 0, reason: 'invalid_delta_db',
    })
    expect(child.sent('set_property').filter((c) => c[1] === 'volume')).toEqual([])
  })

  it('duck while paused is refused with the state as reason', async () => {
    const child = await playing()
    await post('/pause')
    expect((await post('/volume/duck', { delta_db: 20 })).body).toEqual({
      ducked: false, previous_volume_percent: 100, current_volume_percent: 100, delta_db: 20, reason: 'state_paused',
    })
    expect(child.sent('set_property').filter((c) => c[1] === 'volume')).toEqual([])
  })
})

describe('duck is gated on the active zone (duckZone.test.ts)', () => {
  beforeEach(async () => {
    await wire('alsa', { controller: controller() })
  })

  it('attenuates when content is in the kitchen', async () => {
    const child = await playing()
    const ducked = await post('/volume/duck', { delta_db: 20 })
    expect(ducked.body).toMatchObject({ ducked: true, current_volume_percent: 10 })
    expect(child.sent('set_property')).toContainEqual(['set_property', 'volume', 10])
  })

  // spec: audio-duck-on-wake/chime-fires-while-content-plays-in-the-living-room
  it('is a no-op in the living room (zone_living_room), sends no IPC, and the paired restore is a no-op', async () => {
    expect((await post('/output/zone', { zone: 'living_room' })).body).toEqual({ ok: true, zone: 'living_room' })
    const child = await playing()
    const from = child.commands.length

    const ducked = await post('/volume/duck', { delta_db: 20 })
    expect(ducked.body).toEqual({
      ducked: false, previous_volume_percent: 100, current_volume_percent: 100, delta_db: 20, reason: 'zone_living_room',
    })
    const restored = await post('/volume/restore')
    expect(restored.body).toEqual({ restored: false, current_volume_percent: 100, reason: 'no_prior_duck' })
    expect(commandsSince(child, from)).toEqual([])
  })

  it('restores the pre-duck volume even if the zone moved to living_room after the duck', async () => {
    const child = await playing()
    expect((await post('/volume/duck', { delta_db: 20 })).body.ducked).toBe(true)
    expect((await post('/output/zone', { zone: 'living_room' })).body).toEqual({ ok: true, zone: 'living_room' })

    const restored = await post('/volume/restore')
    expect(restored.body).toEqual({ restored: true, current_volume_percent: 100 })
    expect(child.sent('set_property')).toContainEqual(['set_property', 'volume', 100])
  })

  it('a living_room no-op duck is not "restored" into an attenuation after switching to kitchen', async () => {
    expect((await post('/output/zone', { zone: 'living_room' })).body.ok).toBe(true)
    const child = await playing()
    expect((await post('/volume/duck', { delta_db: 20 })).body.ducked).toBe(false)
    expect((await post('/output/zone', { zone: 'kitchen' })).body).toEqual({ ok: true, zone: 'kitchen' })

    const restored = await post('/volume/restore')
    expect(restored.body).toEqual({ restored: false, current_volume_percent: 100, reason: 'no_prior_duck' })
    expect(child.sent('set_property').filter((c) => c[1] === 'volume')).toEqual([])
  })
})

// ── RADIOBOX_AUDIO_OUT=null ──────────────────────────────────────────────────

describe('null audio (RADIOBOX_AUDIO_OUT=null)', () => {
  beforeEach(() => {
    initAudioOut('null')
  })

  it('startPlayback goes straight to playing with no mpv child', async () => {
    const started = await startPlayback(EPISODE)
    const expected = {
      state: 'playing',
      title: 'More or Less: Averages',
      source: 'tier1',
      startedAt: expect.any(String),
      duration: null,
      programmeId: 'b006qshd',
      episodePid: 'p0core001',
    }
    expect(started).toEqual(expected)
    expect(getState()).toEqual(expected)
    expect(await state()).toEqual({
      state: 'playing',
      title: 'More or Less: Averages',
      source: 'tier1',
      startedAt: started.startedAt,
      duration: null,
      programme_id: 'b006qshd',
      episode_pid: 'p0core001',
    })
    expect(fakeMpv.children).toEqual([])
  })

  it('pause, unpause and stop short-circuit to paused / playing / idle without a child', async () => {
    await startPlayback(EPISODE)
    expect((await post('/pause')).body).toEqual({ state: 'paused', title: 'More or Less: Averages', started_at: expect.any(String) })
    expect((await state()).state).toBe('paused')
    expect((await post('/unpause')).body).toEqual({ state: 'playing', title: 'More or Less: Averages', started_at: expect.any(String) })
    expect((await state()).state).toBe('playing')
    expect((await post('/stop')).body).toEqual({ state: 'idle', title: 'More or Less: Averages', started_at: expect.any(String) })
    expect((await state()).state).toBe('idle')
    expect(fakeMpv.children).toEqual([])
  })

  it('duck and restore answer mpv_not_running / no_prior_duck', async () => {
    await startPlayback(EPISODE)
    expect((await post('/volume/duck', { delta_db: 20 })).body).toEqual({
      ducked: false, previous_volume_percent: 100, current_volume_percent: 100, delta_db: 20, reason: 'mpv_not_running',
    })
    expect((await post('/volume/restore')).body).toEqual({
      restored: false, current_volume_percent: 100, reason: 'no_prior_duck',
    })
  })

  it('seek behaves as disconnected: absolute is accepted as-is, relative_on_demand without a clamp signal', async () => {
    // A connected mpv first, so the seek cannot be answered by a lingering socket.
    initAudioOut('alsa')
    await playing()
    initAudioOut('null')
    await startPlayback(EPISODE)
    expect(fakeMpv.children[0].exited).toBe(true)

    expect(await post('/seek', { position_s: 30 })).toEqual({ status: 200, body: { ok: true, position_s: 30 } })
    expect(await post('/seek', { mode: 'relative_on_demand', delta_s: 10 })).toEqual({ status: 200, body: { ok: true, clamped: null } })
  })
})
