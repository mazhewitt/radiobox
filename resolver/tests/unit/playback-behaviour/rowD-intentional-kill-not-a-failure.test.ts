/**
 * Row D of openspec/changes/resolver-playback-pause-and-respawn-fixes: an
 * intentional kill is not a failed attempt. `live-radio` ADDED requirement
 * "A resolver-initiated mpv replacement is not a failed recovery attempt".
 *
 * The resolver kills mpv itself to replace it (here: a zone switch on the
 * PipeWire path). That kill still delivers the child's `exit` to the
 * per-spawn exit handler. Inside an open stall episode it was counted as one
 * more failed attempt and booked a backoff respawn on top of the replacement
 * (task 4.1); outside one it wrote `error / playback_exited` into `/state`
 * until the replacement spawned (task 4.2).
 *
 * Public surface only (ADR 0001 step 1): the HTTP routes (registerPlayRoute,
 * which also registers the zone routes), the Player's exported functions and
 * the composition-root wiring in tests/support/playerWiring.ts, against the
 * fake mpv. The PipeWire controller and the AirPlay session are injected at
 * the wiring's external boundary.
 *
 * Because that exit is now ignored, a replacement that fails after the kill
 * and before its new mpv spawns (the BBC cookie jar is unreadable while
 * Chromium relaunches) must settle `/state` itself: it may not keep reporting
 * the killed stream as `playing`. Chromium is faked at its CDP boundary
 * (`playwright`), and the wiring launches the browser as index.ts does.
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

// Chromium over CDP: a browser whose BBC cookie jar can be taken down (as while
// the browser relaunches, when every context read throws).
const cdp = vi.hoisted(() => {
  const jar = { down: false }
  const context = {
    cookies: async () => {
      if (jar.down) throw new Error('Target page, context or browser has been closed')
      return [{ name: 'ckns_atkn', value: 'token' }]
    },
    newPage: async () => ({ evaluate: async () => 'probably' }),
    close: async () => {},
  }
  const browser = { version: () => 'fake-chromium', newContext: async () => context, on: () => {}, close: async () => {} }
  return { jar, chromium: { connectOverCDP: async () => browser } }
})
vi.mock('playwright', async (orig) => ({ ...(await orig<typeof import('playwright')>()), chromium: cdp.chromium }))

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

const EPISODE: ContentRef = {
  url: 'https://media.example.invalid/podcasts/episode-1.mp3',
  title: 'Episode 1',
  source: 'tier1',
  tier: 'tier1',
  cookieRequired: false,
  programmeId: 'b006qshd',
  episodePid: 'p0episode1',
}

/** UK live radio on BBC's master URL: /play attaches the BBC cookie jar to it (BBC host). */
const LIVE_BBC: ContentRef = {
  url: 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.m3u8',
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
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

const resolver = {
  resolveContent: vi.fn(async () => { throw new Error('rowD: resolveContent not expected') }),
  searchAudio: vi.fn(async () => { throw new Error('rowD: searchAudio not expected') }),
} as unknown as Resolver

/** Wire the Player on PipeWire, as index.ts does, with both zones reachable. */
async function wirePipewire(opts: { browser?: boolean } = {}): Promise<void> {
  wiring = await wirePlayer({
    ...opts,
    audioOut: 'pipewire',
    zoneStatePath: join(zoneDir, `zone-${++zoneFile}.json`),
    controller: {
      listAvailableZones: async () => ['kitchen', 'living_room'],
      isZoneReachable: async () => true,
    },
    airplaySession: async (action) => { sessions.push(action) },
    livingRoomMonitorIntervalMs: 1_000,
  })
}

function device(child: FakeMpvChild): string | true | undefined {
  return child.arg('--audio-device')
}

function postZone(zone: string) {
  return app.inject({ method: 'POST', url: '/output/zone', payload: { zone } })
}

async function playPlaying(ref: ContentRef): Promise<FakeMpvChild> {
  await drive(startPlayback(ref))
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

/** Stall `child` (three ticks, then frozen) until the watchdog respawns it. */
async function stallUntilRespawn(child: FakeMpvChild, count: number): Promise<FakeMpvChild> {
  for (let i = 0; i < 3; i++) {
    child.tickPlaybackTime(1)
    await advance(1_000, { stepMs: 100 })
  }
  await advanceUntil(() => respawns().length === count, { stepMs: 100, maxMs: 10_000 })
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

beforeAll(async () => {
  zoneDir = mkdtempSync(join(tmpdir(), 'rowD-behaviour-'))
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
  cdp.jar.down = false
  sessions = []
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

describe('row D: the resolver killing mpv to replace it is not a failed attempt', () => {
  // spec: live-radio/a-zone-switch-during-a-stall-episode-replaces-mpv-once
  it('a zone switch inside an open stall episode replaces mpv once, books no backoff respawn, and leaves consecutive unchanged', async () => {
    useFakeClock()
    await wirePipewire()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })

    // The stall episode opens: the watchdog's first respawn (consecutive 1).
    // The respawned mpv plays with no progress, so the episode stays open.
    const first = await playPlaying(LIVE)
    expect(device(first)).toBe('pipewire/kitchen')
    const second = await stallUntilRespawn(first, 1)
    expect(respawns()[0].attrs).toMatchObject({ consecutive: 1 })
    expect(fakeMpv.children).toHaveLength(2)

    const res = await drive(postZone('living_room'))
    expect(res.json()).toEqual({ ok: true, zone: 'living_room' })
    await flushIo()

    // Exactly one replacement, on the new zone.
    expect(second.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(3)
    const third = fakeMpv.latest()
    expect(device(third)).toBe('pipewire/living_room')
    expect(third.url).toBe(LIVE.url)
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })

    // Past the episode's next backoff step (5 s): no booked respawn replaces
    // the fresh mpv. (The watchdog's own stall window on it is 6 s.)
    await advance(5_500, { stepMs: 100 })
    expect(third.signals).toEqual([])
    expect(fakeMpv.children).toHaveLength(3)
    expect(respawns()).toHaveLength(1)

    // The replacement stalls too: the watchdog's next respawn continues the
    // episode at consecutive 2 (the switch did not advance it), as a stall.
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(respawns()[1].attrs).toMatchObject({ reason: 'stall', consecutive: 2 })
    expect(fakeMpv.children).toHaveLength(4)
    expect(device(fakeMpv.latest())).toBe('pipewire/living_room')
  })

  it.each<[string, ContentRef]>([['live radio', LIVE], ['on-demand content', EPISODE]])(
    'outside a stall episode, /state never passes through error / playback_exited during a zone switch (%s)',
    async (_label, ref) => {
      useFakeClock()
      await wirePipewire()
      fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
      await playPlaying(ref)

      const seen: Array<{ state: string; error?: string }> = []
      let settled = false
      const pending = postZone('living_room').then((r) => { settled = true; return r })
      while (!settled) {
        const s = getState()
        seen.push({ state: s.state, ...(s.error ? { error: s.error.message } : {}) })
        await advance(10, { stepMs: 10 })
      }
      expect((await pending).json()).toEqual({ ok: true, zone: 'living_room' })
      await flushIo()

      expect(seen.filter((s) => s.state === 'error')).toEqual([])
      expect(fakeMpv.children).toHaveLength(2)
      expect(device(fakeMpv.latest())).toBe('pipewire/living_room')
      expect(getState()).toMatchObject({ state: 'playing', title: ref.title })
      expect(getState().error).toBeUndefined()
    },
  )

  it("/state never passes through error / playback_exited during the watchdog's own respawn", async () => {
    useFakeClock()
    await wirePipewire()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)

    const seen: Array<{ state: string; error?: string }> = []
    for (let i = 0; i < 3; i++) {
      first.tickPlaybackTime(1)
      await advance(1_000, { stepMs: 100 })
    }
    while (respawns().length === 0) {
      const s = getState()
      seen.push({ state: s.state, ...(s.error ? { error: s.error.message } : {}) })
      await advance(10, { stepMs: 10 })
    }
    await flushIo()

    expect(seen.filter((s) => s.state === 'error')).toEqual([])
    expect(first.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(2)
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })
  })

  // spec: live-radio/a-replacement-outside-a-stall-episode-never-reports-an-error
  it('outside a stall episode, a zone switch and a watchdog respawn each go to loading then playing on the replacement, never error', async () => {
    useFakeClock()
    await wirePipewire()
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)

    // From here every replacement mpv starts but has not begun playing yet.
    fakeMpv.defaults({ autoPlay: false, properties: { 'playback-time': 100 } })
    const sample = (seen: Array<{ state: string; error?: string }>) => {
      const s = getState()
      seen.push({ state: s.state, ...(s.error ? { error: s.error.message } : {}) })
    }

    // 1. The user switches the content zone.
    const seenSwitch: Array<{ state: string; error?: string }> = []
    let settled = false
    const pending = postZone('living_room').then((r) => { settled = true; return r })
    while (!settled) {
      sample(seenSwitch)
      await advance(10, { stepMs: 10 })
    }
    expect((await pending).json()).toEqual({ ok: true, zone: 'living_room' })
    await flushIo()
    sample(seenSwitch)
    expect(first.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(2)
    const second = fakeMpv.latest()
    expect(seenSwitch.filter((s) => s.state === 'error')).toEqual([])
    expect(getState()).toMatchObject({ state: 'loading', title: 'Radio 4' })
    second.play()
    await advanceUntil(() => getState().state === 'playing', { stepMs: 10, maxMs: 5_000 })
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })
    expect(getState().error).toBeUndefined()

    // 2. The watchdog respawns the replacement when it stalls (no episode was open).
    const seenRespawn: Array<{ state: string; error?: string }> = []
    for (let i = 0; i < 3; i++) {
      second.tickPlaybackTime(1)
      await advance(1_000, { stepMs: 100 })
    }
    await advanceUntil(() => { sample(seenRespawn); return fakeMpv.children.length >= 3 }, { stepMs: 10, maxMs: 10_000 })
    await flushIo()
    sample(seenRespawn)
    expect(second.signals).toEqual(['SIGTERM'])
    expect(respawns()[0].attrs).toMatchObject({ consecutive: 1 })
    expect(seenRespawn.filter((s) => s.state === 'error')).toEqual([])
    expect(getState()).toMatchObject({ state: 'loading', title: 'Radio 4' })
    fakeMpv.latest().play()
    await advanceUntil(() => getState().state === 'playing', { stepMs: 10, maxMs: 5_000 })
    expect(getState()).toMatchObject({ state: 'playing', title: 'Radio 4' })
    expect(getState().error).toBeUndefined()
  })
})

describe('row D: a replacement that fails after the kill, before its new mpv spawns, does not leave /state playing', () => {
  async function playWithCookies(ref: ContentRef): Promise<FakeMpvChild> {
    const child = await playPlaying(ref)
    expect(child.arg('--http-header-fields')).toBe('Cookie: ckns_atkn=token')
    return child
  }

  // spec: live-radio/a-replacement-that-fails-before-its-new-mpv-spawns-does-not-keep-reporting-the-killed-stream
  it('a zone switch outside a stall episode ends in error, with no mpv left reported as playing', async () => {
    useFakeClock()
    await wirePipewire({ browser: true })
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playWithCookies(LIVE_BBC)

    cdp.jar.down = true
    const res = await drive(postZone('living_room'))
    expect(res.statusCode).toBe(500)
    await flushIo()

    expect(first.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(1)
    expect(getState()).toMatchObject({ state: 'error', title: 'BBC Radio 4' })
    expect(getState().error?.message).toContain('Target page, context or browser has been closed')

    // Nothing is left pretending: no replacement, still error 30 s later.
    await advance(30_000, { stepMs: 100 })
    expect(fakeMpv.children).toHaveLength(1)
    expect(getState().state).toBe('error')
  })

  // spec: live-radio/a-replacement-that-fails-before-its-new-mpv-spawns-does-not-keep-reporting-the-killed-stream
  it('a zone switch inside a stall episode counts as one more failed attempt and the booked respawn recovers', async () => {
    useFakeClock()
    await wirePipewire({ browser: true })
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playWithCookies(LIVE_BBC)
    const second = await stallUntilRespawn(first, 1)

    cdp.jar.down = true
    const res = await drive(postZone('living_room'))
    expect(res.statusCode).toBe(500)
    await flushIo()
    expect(second.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(2)
    // A backoff respawn is booked (the episode's next step), not a stale `playing`.
    expect(getState().state).toBe('loading')

    cdp.jar.down = false
    await advanceUntil(() => respawns().length === 2, { stepMs: 100, maxMs: 10_000 })
    await flushIo()
    expect(respawns()[1].attrs).toMatchObject({ reason: 'respawn_failed', consecutive: 2 })
    expect(fakeMpv.children).toHaveLength(3)
    expect(fakeMpv.latest().url).toBe(LIVE_BBC.url)
    expect(getState()).toMatchObject({ state: 'playing', title: 'BBC Radio 4' })
  })

  it('a fresh /play over a playing stream ends in error, not the killed stream playing', async () => {
    useFakeClock()
    await wirePipewire({ browser: true })
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const first = await playPlaying(LIVE)

    cdp.jar.down = true
    await expect(drive(startPlayback(LIVE_BBC))).rejects.toThrow('Target page, context or browser has been closed')
    await flushIo()

    expect(first.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(1)
    expect(getState().state).toBe('error')
  })

  // spec: live-radio/a-replacement-that-fails-before-its-new-mpv-spawns-does-not-keep-reporting-the-killed-stream
  it('a rewind from live (master to shim swap) ends in error, not the killed master playing', async () => {
    useFakeClock()
    await wirePipewire({ browser: true })
    fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
    const master = await playWithCookies({ ...LIVE_BBC, cookieRequired: true })

    cdp.jar.down = true
    const res = await drive(app.inject({ method: 'POST', url: '/seek', payload: { mode: 'relative_back_from_live', position_s: 600 } }))
    expect(res.json()).toMatchObject({ ok: false, error: { kind: 'internal', message: 'Target page, context or browser has been closed' } })
    await flushIo()

    expect(master.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(1)
    expect(getState().state).toBe('error')
  })
})
