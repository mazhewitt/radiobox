/**
 * Row F of openspec/changes/resolver-playback-pause-and-respawn-fixes: the
 * stall ledger (the stall episode: `consecutive`, the backoff step and the
 * 10-minute clock) across a stream swap. Decided 2026-09-29 (Maz): swaps the
 * resolver makes itself keep the ledger; user seeks reset it. `live-radio`
 * ADDED requirement "A stall episode survives the resolver's own stream swaps
 * and ends at a user seek".
 *
 * - Resolver swaps (task 6.1): the automatic shim → live swap near the
 *   snapshot edge, and its EOF retry, keep the open episode.
 * - User seeks (task 6.2, guards): `/seek` `live_edge` from the shim and
 *   `relative_back_from_live` from the master start a fresh episode. Every
 *   accepted user seek does, the in-stream seek on the shim (no swap)
 *   included (scope confirmed by Maz 2026-09-29).
 * - A user seek that reaches no playing stream, because a backoff respawn is
 *   still booked (mpv gone or at its end), held by a /pause, or already fired
 *   and waiting behind the seek, resets the ledger too: that respawn stays
 *   and recovers playback, at once, as the first attempt (`consecutive` 1) of
 *   a fresh episode.
 *
 * Public surface only (ADR 0001 step 1): the /seek route, the Player's
 * exported functions and init* config, against the fake mpv. The auto-swap's
 * HEAD probe is faked at global `fetch`.
 */
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import Fastify, { type FastifyInstance } from 'fastify'

vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

import { fakeMpv, useFakeClock, advance, advanceUntil, drive, flushIo, type FakeMpvChild } from '../../support/fakeMpv.js'
import {
  initAudioOut,
  initMpvIpcSocketPath,
  startPlayback,
  stopPlayback,
  pausePlayback,
  unpausePlayback,
  getState,
  type ContentRef,
} from '../../../src/playback.js'
import { registerSeekRoute } from '../../../src/seekRoute.js'

const LIVE: ContentRef = {
  url: 'https://media.example.invalid/hls/uk/bbc_radio_fourfm.m3u8',
  title: 'Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
  cookieRequired: false,
}

const TEN_MINUTES_MS = 600_000
// Every shim snapshot is this long.
const SHIM_DURATION_S = 5_400
// A shim playhead well behind the snapshot edge, and one inside the 45 s
// auto-swap threshold.
const FAR_FROM_EDGE_S = 2_000
const NEAR_EDGE_S = SHIM_DURATION_S - 30

const isShim = (c: FakeMpvChild): boolean => typeof c.url === 'string' && c.url.includes('/live-shim/')

// ── Span capture (serialised stderr JSON lines, as the log shipper reads them) ──

let stderrLines: string[] = []

interface Span {
  stage: string
  t_start_unix_ns: number
  attrs: Record<string, unknown>
}

function spans(stage: string): Span[] {
  const out: Span[] = []
  for (const line of stderrLines) {
    try {
      const o = JSON.parse(line)
      if (o && o.stage === stage) out.push(o as Span)
    } catch { /* not a span */ }
  }
  return out
}

/** Watchdog respawns (not give-ups), in order. */
const respawns = (): Span[] => spans('resolver.mpv.respawn').filter((s) => s.attrs.reason !== 'playback_stalled_repeatedly')
const giveUps = (): Span[] => spans('resolver.mpv.respawn').filter((s) => s.attrs.reason === 'playback_stalled_repeatedly')
const startMs = (s: Span): number => Math.round(s.t_start_unix_ns / 1_000_000)

// ── The network boundary: the auto-swap's HEAD probe ─────────────────────────

let masterReachable = true

function stubProbe(): void {
  masterReachable = true
  vi.stubGlobal('fetch', vi.fn(async () => new Response(null, { status: masterReachable ? 200 : 503 })))
}

// ── Harness ──────────────────────────────────────────────────────────────────

let app: FastifyInstance
// Where the next shim mpv's playhead starts (frozen there: the stall persists).
let shimPlayheadS = FAR_FROM_EDGE_S

function seek(body: Record<string, unknown>) {
  return drive(app.inject({ method: 'POST', url: '/seek', payload: body }), { stepMs: 100 })
}

/** /play live radio on its master URL; the master mpv reaches `playing`. */
async function playMaster(): Promise<FakeMpvChild> {
  await drive(startPlayback(LIVE))
  await flushIo()
  expect(getState().state).toBe('playing')
  return fakeMpv.latest()
}

/** Rewind from the master onto the shim (a user seek). */
async function rewindOntoShim(): Promise<FakeMpvChild> {
  const res = await seek({ mode: 'relative_back_from_live', position_s: 600 })
  expect(res.json()).toMatchObject({ ok: true, swapped: true })
  const shim = fakeMpv.latest()
  expect(isShim(shim)).toBe(true)
  await flushIo()
  expect(getState().state).toBe('playing')
  return shim
}

/** Wait (on the frozen stream) until `n` watchdog respawns have run and their mpv is up. */
async function untilRespawns(n: number): Promise<void> {
  await advanceUntil(() => respawns().length === n, { stepMs: 100, maxMs: 60_000 })
  await flushIo()
}

/** Wait until the watchdog gives up; returns when it did. */
async function untilGiveUp(): Promise<number> {
  await advanceUntil(() => getState().error?.message.includes('playback_stalled_repeatedly') === true, { stepMs: 500, maxMs: 700_000 })
  return Date.now()
}

/**
 * /play, rewind onto the shim, and open a stall episode there with two
 * respawns. The second respawn's shim lands near the snapshot edge, so the
 * automatic swap to the master fires as soon as it plays (when the master is
 * reachable). Returns the episode's first stall time.
 */
async function episodeOnShimEndingNearEdge(): Promise<{ firstStallAt: number; nearEdge: FakeMpvChild }> {
  await playMaster()
  await rewindOntoShim()
  await untilRespawns(1)
  expect(isShim(fakeMpv.latest())).toBe(true)
  shimPlayheadS = NEAR_EDGE_S
  await untilRespawns(2)
  expect(respawns().map((s) => s.attrs.consecutive)).toEqual([1, 2])
  // master, the rewound shim, respawn 1's shim, respawn 2's near-edge shim.
  const nearEdge = fakeMpv.children[3]
  expect(isShim(nearEdge)).toBe(true)
  expect(nearEdge.properties['playback-time']).toBe(NEAR_EDGE_S)
  return { firstStallAt: startMs(respawns()[0]), nearEdge }
}

/**
 * After a resolver swap onto the master, the master stalls too. The episode
 * carries on: the next respawn is attempt 3, one 10 s backoff step after
 * attempt 2, and the watchdog gives up 10 minutes after the episode's FIRST
 * stall (on the shim), counting every attempt on both streams.
 */
async function expectLedgerKeptAcrossSwap(firstStallAt: number): Promise<void> {
  await untilRespawns(3)
  const list = respawns()
  expect(list[2].attrs).toMatchObject({ reason: 'stall', consecutive: 3 })
  expect(startMs(list[2]) - startMs(list[1])).toBeGreaterThanOrEqual(10_000)
  expect(startMs(list[2]) - startMs(list[1])).toBeLessThanOrEqual(10_500)
  expect(isShim(fakeMpv.latest())).toBe(false)

  const gaveUpAt = await untilGiveUp()
  expect(gaveUpAt - firstStallAt).toBeGreaterThanOrEqual(TEN_MINUTES_MS)
  expect(gaveUpAt - firstStallAt).toBeLessThan(TEN_MINUTES_MS + 10_000)
  const attempts = respawns().length
  expect(giveUps()).toHaveLength(1)
  expect(giveUps()[0].attrs).toMatchObject({ attempts, consecutive: attempts + 1 })
}

/**
 * The stream a user seek landed on stalls: a fresh episode. It respawns at
 * once with `consecutive` 1, and the give-up comes 10 minutes after THAT
 * stall, counting only the attempts made since the seek.
 */
async function expectFreshLedgerAfterSeek(respawnsBeforeSeek: number): Promise<void> {
  await untilRespawns(respawnsBeforeSeek + 1)
  const fresh = respawns()[respawnsBeforeSeek]
  expect(fresh.attrs).toMatchObject({ reason: 'stall', consecutive: 1 })

  const gaveUpAt = await untilGiveUp()
  expect(gaveUpAt - startMs(fresh)).toBeGreaterThanOrEqual(TEN_MINUTES_MS)
  const attemptsSinceSeek = respawns().length - respawnsBeforeSeek
  expect(giveUps()[0].attrs).toMatchObject({ attempts: attemptsSinceSeek, consecutive: attemptsSinceSeek + 1 })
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

beforeEach(() => {
  stderrLines = []
  vi.spyOn(process.stderr, 'write').mockImplementation((chunk: string | Uint8Array) => {
    stderrLines.push(...String(chunk).split('\n').filter((l) => l.length > 0))
    return true
  })
  useFakeClock()
  stubProbe()
  shimPlayheadS = FAR_FROM_EDGE_S
  // Every mpv is frozen (playback-time never advances): the stall persists.
  // Master mpvs sit at 100 s; shim mpvs at `shimPlayheadS` of a 90-minute snapshot.
  fakeMpv.defaults({ autoPlay: true, properties: { 'playback-time': 100 } })
  fakeMpv.onSpawn((c) => {
    if (!isShim(c)) return
    c.setProperty('duration', SHIM_DURATION_S)
    c.setProperty('playback-time', shimPlayheadS)
    c.setProperty('time-pos', shimPlayheadS)
    c.setProperty('seekable', true)
  })
})

afterEach(async () => {
  await drive(stopPlayback())
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  fakeMpv.reset()
})

// ── 6.1: the resolver's own swaps keep the ledger ────────────────────────────

describe('a swap the resolver makes itself keeps the stall episode', () => {
  // spec: latency-observability/respawn-span-captures-watchdog-recovery
  // spec: live-radio/the-automatic-swap-back-to-live-keeps-the-stall-episode
  it('the automatic shim → live swap: the master stall is attempt 3 after the 10 s step, and the give-up is 10 min after the first stall', async () => {
    const { firstStallAt, nearEdge } = await episodeOnShimEndingNearEdge()
    // The near-edge shim swaps itself for the master (master probe reachable).
    await advanceUntil(() => !isShim(fakeMpv.latest()), { stepMs: 100, maxMs: 5_000 })
    await flushIo()
    expect(nearEdge.signals).toEqual(['SIGTERM'])
    expect(spans('resolver.mpv.shim_to_live_swap').map((s) => s.attrs.reason)).toEqual(['auto_swap'])

    await expectLedgerKeptAcrossSwap(firstStallAt)
  })

  // spec: live-radio/the-automatic-swap-back-to-live-keeps-the-stall-episode
  it('the EOF retry on the shim near its edge: the master stall is attempt 3 after the 10 s step, and the give-up is 10 min after the first stall', async () => {
    masterReachable = false
    const { firstStallAt, nearEdge } = await episodeOnShimEndingNearEdge()
    // The auto-swap's probe failed: the near-edge shim is still up.
    expect(nearEdge.signals).toEqual([])
    expect(spans('resolver.mpv.shim_to_live_swap')).toEqual([])

    nearEdge.emitProperty('eof-reached', true)
    await advanceUntil(() => !isShim(fakeMpv.latest()), { stepMs: 100, maxMs: 5_000 })
    await flushIo()
    expect(spans('resolver.mpv.shim_to_live_swap').map((s) => s.attrs.reason)).toEqual(['watchdog_eof_retry'])

    await expectLedgerKeptAcrossSwap(firstStallAt)
  })
})

// ── 6.2: a user seek starts a fresh ledger ───────────────────────────────────

describe('a user seek starts a fresh stall episode', () => {
  // spec: latency-observability/respawn-span-captures-watchdog-recovery
  // spec: live-radio/a-user-seek-starts-a-fresh-stall-episode
  it('/seek live_edge from a stalling shim: the master stall respawns at once with consecutive 1 and a fresh 10-minute ceiling', async () => {
    await playMaster()
    await rewindOntoShim()
    await untilRespawns(2)
    expect(respawns().map((s) => s.attrs.consecutive)).toEqual([1, 2])

    const res = await seek({ mode: 'live_edge' })
    expect(res.json()).toMatchObject({ ok: true, swapped: true })
    expect(isShim(fakeMpv.latest())).toBe(false)

    await expectFreshLedgerAfterSeek(2)
  })

  // spec: live-radio/a-user-seek-starts-a-fresh-stall-episode
  it('/seek relative_back_from_live from a stalling master: the shim stall respawns at once with consecutive 1 and a fresh 10-minute ceiling', async () => {
    await playMaster()
    await untilRespawns(2)
    expect(respawns().map((s) => s.attrs.consecutive)).toEqual([1, 2])

    await rewindOntoShim()

    await expectFreshLedgerAfterSeek(2)
  })

  it('an in-stream /seek on a stalling shim (no swap) also starts a fresh episode', async () => {
    await playMaster()
    const shim = await rewindOntoShim()
    await untilRespawns(1)
    const respawned = fakeMpv.latest()
    expect(isShim(respawned)).toBe(true)
    expect(respawned).not.toBe(shim)

    const res = await seek({ mode: 'relative_back_from_live', position_s: 60 })
    expect(res.json()).toEqual({ ok: true, rewound_s: 60 })
    expect(respawned.sent('seek')).toEqual([['seek', -60, 'relative']])
    expect(fakeMpv.latest()).toBe(respawned)

    await expectFreshLedgerAfterSeek(1)
  })

  it('a user seek while a backoff respawn is booked (mpv gone) resets the ledger and leaves that respawn to recover playback at once', async () => {
    await playMaster()
    await untilRespawns(1)
    fakeMpv.latest().exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')
    const children = fakeMpv.children.length
    // The exit booked the next respawn a backoff step after respawn 1.
    const bookedFor = startMs(respawns()[0]) + 5_000

    // mpv is gone, so the seek is accepted without reaching a stream.
    const res = await seek({ position_s: 30 })
    expect(res.json()).toMatchObject({ ok: true })
    const seekedAt = Date.now()
    expect(bookedFor - seekedAt).toBeGreaterThan(1_000)

    await untilRespawns(2)
    // A fresh episode: the respawn runs at once, as its first attempt.
    expect(respawns()[1].attrs).toMatchObject({ reason: 'exited', consecutive: 1 })
    expect(startMs(respawns()[1]) - seekedAt).toBeLessThan(500)
    expect(fakeMpv.children).toHaveLength(children + 1)
    expect(getState().state).toBe('playing')
    // ... with a fresh backoff: the next stall is attempt 2, 5 s later.
    await untilRespawns(3)
    expect(respawns()[2].attrs).toMatchObject({ reason: 'stall', consecutive: 2 })
  })

  it('a user seek while the booked respawn is held by a /pause (the voice path) resets the ledger, and /unpause lets that respawn recover playback', async () => {
    await playMaster()
    await untilRespawns(1)
    fakeMpv.latest().exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')
    const children = fakeMpv.children.length

    // The wake's /pause holds the booked respawn (row A).
    expect((await drive(pausePlayback())).state).toBe('paused')
    const res = await seek({ position_s: 30 })
    expect(res.json()).toMatchObject({ ok: true })
    await advance(10_000, { stepMs: 100 })
    expect(fakeMpv.children).toHaveLength(children)
    expect(getState().state).toBe('paused')

    const unpausedAt = Date.now()
    await drive(unpausePlayback())
    await untilRespawns(2)
    expect(respawns()[1].attrs).toMatchObject({ reason: 'exited', consecutive: 1 })
    expect(startMs(respawns()[1]) - unpausedAt).toBeLessThan(500)
    expect(fakeMpv.children).toHaveLength(children + 1)
    expect(getState().state).toBe('playing')
  })

  // spec: live-radio/a-seek-that-reaches-no-stream-leaves-the-booked-respawn-to-recover
  it('a user seek long after the booked respawn was held measures the 10-minute ceiling from the seek, not the first stall', async () => {
    await playMaster()
    await untilRespawns(1)
    const firstStallAt = startMs(respawns()[0])
    fakeMpv.latest().exit(2)
    await flushIo()
    expect(getState().state).toBe('loading')
    const children = fakeMpv.children.length

    // The /pause holds the booked respawn for 5 minutes of the episode's clock.
    expect((await drive(pausePlayback())).state).toBe('paused')
    await advance(300_000, { stepMs: 1_000 })
    expect(fakeMpv.children).toHaveLength(children)
    const res = await seek({ position_s: 30 })
    expect(res.json()).toMatchObject({ ok: true })
    const seekedAt = Date.now()
    expect(seekedAt - firstStallAt).toBeGreaterThanOrEqual(300_000)

    const unpausedAt = Date.now()
    await drive(unpausePlayback())
    await untilRespawns(2)
    expect(respawns()[1].attrs).toMatchObject({ reason: 'exited', consecutive: 1 })
    expect(startMs(respawns()[1]) - unpausedAt).toBeLessThan(500)
    expect(fakeMpv.children).toHaveLength(children + 1)
    expect(getState().state).toBe('playing')

    // The frozen stream stalls on: the give-up comes 10 minutes after the
    // seek, counting only the attempts made since it.
    const gaveUpAt = await untilGiveUp()
    expect(gaveUpAt - seekedAt).toBeGreaterThanOrEqual(TEN_MINUTES_MS)
    expect(gaveUpAt - seekedAt).toBeLessThan(TEN_MINUTES_MS + 60_000)
    const attemptsSinceSeek = respawns().length - 1
    expect(giveUps()[0].attrs).toMatchObject({ attempts: attemptsSinceSeek, consecutive: attemptsSinceSeek + 1 })
  })

  it('a user seek still waiting for the queue when the booked respawn fires leaves that respawn to recover playback', async () => {
    await playMaster()
    await untilRespawns(1)
    // End of stream inside the episode: a respawn is booked, mpv (`--idle=once`) not gone yet.
    const ended = fakeMpv.latest()
    ended.emitProperty('eof-reached', true)
    await flushIo()
    expect(getState().state).toBe('loading')
    const children = fakeMpv.children.length
    const bookedFor = startMs(respawns()[0]) + 5_000

    // The seek reaches mpv just before the booked respawn is due, and mpv's
    // answer arrives after it fired: the respawn waits behind the seek.
    await advance(bookedFor - 30 - Date.now())
    const held = ended.hold('seek')
    const pending = app.inject({ method: 'POST', url: '/seek', payload: { position_s: 30 } })
    await held.received
    await advance(100)
    expect(respawns()).toHaveLength(1)
    held.release()
    const res = await drive(pending, { stepMs: 100 })
    expect(res.json()).toMatchObject({ ok: true })

    await untilRespawns(2)
    expect(respawns()[1].attrs).toMatchObject({ reason: 'ended', consecutive: 1 })
    expect(ended.signals).toEqual(['SIGTERM'])
    expect(fakeMpv.children).toHaveLength(children + 1)
    expect(getState().state).toBe('playing')
  })
})
