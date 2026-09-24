import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import {
  evaluateWatchdogTick,
  WATCHDOG_MIN_DELTA_S,
  WATCHDOG_BACKOFF_MS,
  WATCHDOG_NO_PLAYBACK_TIME_MS,
  WATCHDOG_RETRY_CEILING_MS,
  type WatchdogObservation,
  type WatchdogDecision,
  __resetWatchdogStateForTests,
  __getWatchdogTrackerForTests,
  evaluateTerminalDuringEpisode,
} from '../../src/watchdog.js'
import { __performWatchdogRespawnForTests, emitRespawnErrorSpan, __hasPendingBackoffRespawnForTests } from '../../src/watchdogRespawn.js'
import {
  initAudioOut,
  __playbackSerialForTests,
  __setPlaybackStateForTests,
  __setContentRefForTests,
  startPlayback,
  pausePlayback,
  unpausePlayback,
  stopPlayback,
  getState,
  type ContentRef,
} from '../../src/playback.js'
import { __runSpawnTimeoutTeardownForTests, __lastSpawnOptsForTests, resumeStartOpts, handleMpvExit } from '../../src/spawnPlayback.js'
import { __setKillMpvForTests } from '../../src/mpvProcess.js'
import { parseMpvMessages } from '../../src/mpvEvents.js'

const URL = 'https://example.bbc.co.uk/live/radio4.m3u8'
const STALL_MS = 6000

function makeTracker() {
  return {
    lastAdvancingPlaybackTime: null as number | null,
    lastAdvanceWallMs: null as number | null,
    playingSinceMs: null as number | null,
    stallEpisode: null as null | {
      url: string
      firstStallMs: number
      lastRespawnMs: number
      attempts: number
      lastPlaybackTime: number
    },
  }
}

function obs(now: number, pt: number | null, overrides: Partial<WatchdogObservation> = {}): WatchdogObservation {
  return {
    nowMs: now,
    playbackTime: pt,
    state: 'playing',
    ipcConnected: true,
    contentRefUrl: URL,
    stallThresholdMs: STALL_MS,
    ...overrides,
  }
}

describe('evaluateWatchdogTick — state machine', () => {
  let tracker: ReturnType<typeof makeTracker>
  beforeEach(() => { tracker = makeTracker() })

  it('records the first sample without firing', () => {
    const r = evaluateWatchdogTick(obs(1000, 0), tracker)
    expect(r.kind).toBe('no-advance-yet')
    expect(tracker.lastAdvancingPlaybackTime).toBe(0)
    expect(tracker.lastAdvanceWallMs).toBe(1000)
  })

  it('returns ok when playback-time advances by >= 0.5s', () => {
    evaluateWatchdogTick(obs(1000, 0), tracker)
    const r = evaluateWatchdogTick(obs(1500, WATCHDOG_MIN_DELTA_S), tracker)
    expect(r.kind).toBe('ok')
    expect(tracker.lastAdvanceWallMs).toBe(1500)
  })

  it('does NOT fire while still inside the stall threshold', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    // Time freezes; only 4s of wall-clock has passed.
    const r = evaluateWatchdogTick(obs(4000, 100.0), tracker)
    expect(r.kind).toBe('no-advance-yet')
  })

  it('fires a respawn after STALL_MS of frozen playback-time', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    const r = evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker)
    expect(r.kind).toBe('respawn')
    if (r.kind === 'respawn') {
      expect(r.stallMs).toBe(STALL_MS)
      expect(r.lastPlaybackTime).toBe(100.0)
      expect(r.consecutive).toBe(1)
    }
    // Recorded in the stall-episode ledger.
    expect(tracker.stallEpisode).toMatchObject({ url: URL, firstStallMs: STALL_MS, lastRespawnMs: STALL_MS, attempts: 1 })
    // Anchors reset so the next tick starts a fresh stall window.
    expect(tracker.lastAdvancingPlaybackTime).toBeNull()
    expect(tracker.lastAdvanceWallMs).toBeNull()
  })

  it('a second stall within 30s respawns again (after the backoff) instead of erroring', () => {
    // First stall → respawn at t=STALL_MS
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    const respawn = evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker)
    expect(respawn.kind).toBe('respawn')

    // The respawned mpv never advances: the second stall is confirmed at
    // t=STALL_MS+500 (anchor) + STALL_MS, inside the old 30 s window.
    evaluateWatchdogTick(obs(STALL_MS + 500, 100.0), tracker) // anchor
    const second = evaluateWatchdogTick(obs(STALL_MS + 500 + STALL_MS, 100.0), tracker)
    expect(second.kind).toBe('respawn')
    if (second.kind === 'respawn') expect(second.consecutive).toBe(2)
  })

  it('after playback has recovered, a later stall respawns again at consecutive 1', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker) // respawn at t=6000

    // Much later; the stream is healthy meanwhile (it advances).
    const farFuture = 30_000 + 10_000
    evaluateWatchdogTick(obs(farFuture - 500, 199.5), tracker) // re-anchor
    evaluateWatchdogTick(obs(farFuture, 200.0), tracker) // advance
    const r = evaluateWatchdogTick(obs(farFuture + STALL_MS, 200.0), tracker)
    expect(r.kind).toBe('respawn')
    if (r.kind === 'respawn') expect(r.consecutive).toBe(1)
  })

  it('skips the check while paused (state !== playing)', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    // playback-time would be frozen for STALL_MS, but state is paused.
    const r = evaluateWatchdogTick(
      obs(STALL_MS, 100.0, { state: 'paused' }),
      tracker,
    )
    expect(r.kind).toBe('paused')
    // And the anchors must NOT be advanced just because we observed a paused tick;
    // otherwise unpause-then-stall would extend the apparent stall window.
    // (Implementation choice: `paused` short-circuits before any bookkeeping.)
    expect(tracker.lastAdvancingPlaybackTime).toBe(100.0)
  })

  it('skips the check when IPC is disconnected', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    const r = evaluateWatchdogTick(
      obs(STALL_MS, 100.0, { ipcConnected: false }),
      tracker,
    )
    expect(r.kind).toBe('ipc-disconnected')
  })

  it('disables itself when stallThresholdMs is 0 (RADIOBOX_PLAYBACK_STALL_MS=0)', () => {
    const r = evaluateWatchdogTick(obs(0, 100.0, { stallThresholdMs: 0 }), tracker)
    expect(r.kind).toBe('disabled')
    // Even after a long pause with frozen pt, still disabled.
    const r2 = evaluateWatchdogTick(obs(STALL_MS, 100.0, { stallThresholdMs: 0 }), tracker)
    expect(r2.kind).toBe('disabled')
  })

  it('reports no-advance-yet when playback-time is still null (loading)', () => {
    const r = evaluateWatchdogTick(obs(0, null), tracker)
    expect(r.kind).toBe('no-advance-yet')
    // Anchors not yet set.
    expect(tracker.lastAdvancingPlaybackTime).toBeNull()
  })
})

// ── Concurrency: watchdog teardown must run through playbackSerial ─────────────
//
// These two cases capture the race described in
// .scratch/playback-watchdog-respawn-outside-queue/:
//
//   On `main`, performWatchdogRespawn and runSpawnTimeoutTeardown call killMpv
//   OUTSIDE playbackSerial, so they can tear down mpvProcess while a queued
//   mutator body (e.g. duckPlayback) is mid-sendIpcCommand.
//
// The microtask-ordering trick:
//   1. Submit a slow queued op via __playbackSerialForTests (records time when it
//      finishes — heldTimes[0]).
//   2. Immediately trigger the watchdog / spawn-timeout teardown (records time
//      when kill fires — killTimes[0]).
//   3. Assert killTimes[0] >= heldTimes[0]:
//      - RED on main: kill fires immediately (outside queue) → kill time < held time
//      - GREEN after fix: kill is queued → kill time >= held time
//
// FAIL REASON ON MAIN:
//   "expected killTimes[0] (e.g. 1716145962440) to be >= heldTimes[0] (e.g. 1716145962470)"
//   Kill ran ~30ms before the held op finished, proving the race.

const STUB_CONTENT_REF: ContentRef = {
  url: 'http://example.invalid/x.m3u8',
  title: 'test stream',
  source: 'tier2',
}

const RESPAWN_DECISION: Extract<WatchdogDecision, { kind: 'respawn' }> = {
  kind: 'respawn',
  stallMs: 6000,
  lastPlaybackTime: 100,
  consecutive: 1,
}

describe('§1.1 — duck during watchdog respawn does not surface IPC-on-closed-socket error', () => {
  beforeEach(() => {
    initAudioOut('null')
    __resetWatchdogStateForTests()
    __setPlaybackStateForTests('playing')
    __setContentRefForTests(STUB_CONTENT_REF)
  })

  afterEach(() => {
    __setKillMpvForTests(null)
    __setContentRefForTests(null)
  })

  it('kill fires AFTER the in-flight queued op resolves (queue ordering invariant)', async () => {
    const killTimes: number[] = []
    __setKillMpvForTests(async () => { killTimes.push(Date.now()) })

    const heldTimes: number[] = []
    // Submit a slow queued op — it holds the queue for ~30ms.
    const held = __playbackSerialForTests(async () => {
      await new Promise<void>((r) => setTimeout(r, 30))
      heldTimes.push(Date.now())
    })

    // Trigger watchdog respawn AFTER the held op is already in-flight.
    // On main: killMpv fires immediately (outside queue) → kill time < held time → FAIL
    // After §2:  kill is inside the queue body  → kill time >= held time → PASS
    const respawn = __performWatchdogRespawnForTests(RESPAWN_DECISION)

    await Promise.allSettled([held, respawn])

    // Invariant: kill must not fire while the queued body is still running.
    expect(killTimes).toHaveLength(1)
    expect(heldTimes).toHaveLength(1)
    expect(killTimes[0]).toBeGreaterThanOrEqual(heldTimes[0])
  })
})

describe('§1.2 — spawn-to-playing timeout teardown runs through the queue', () => {
  beforeEach(() => {
    initAudioOut('null')
    __resetWatchdogStateForTests()
    __setPlaybackStateForTests('loading')
    __setContentRefForTests(STUB_CONTENT_REF)
  })

  afterEach(() => {
    __setKillMpvForTests(null)
    __setContentRefForTests(null)
  })

  it('kill fires AFTER the in-flight queued op resolves (queue ordering invariant)', async () => {
    const killTimes: number[] = []
    __setKillMpvForTests(async () => { killTimes.push(Date.now()) })

    const heldTimes: number[] = []
    // Submit a slow queued op — it holds the queue for ~30ms.
    const held = __playbackSerialForTests(async () => {
      await new Promise<void>((r) => setTimeout(r, 30))
      heldTimes.push(Date.now())
    })

    // Trigger spawn-timeout teardown while the held op is in-flight.
    // On main: killMpv fires immediately (outside queue) → kill time < held time → FAIL
    // After §2:  kill is inside the queue body  → kill time >= held time → PASS
    const teardown = __runSpawnTimeoutTeardownForTests()

    await Promise.allSettled([held, teardown])

    // Invariant: kill must not fire while the queued body is still running.
    expect(killTimes).toHaveLength(1)
    expect(heldTimes).toHaveLength(1)
    expect(killTimes[0]).toBeGreaterThanOrEqual(heldTimes[0])
  })
})

// §1.4 — covers specs/playback/spec.md scenario "Watchdog double-fire is still suppressed".
// The watchdogRespawnInFlight guard is set synchronously BEFORE the queue admits the
// body, so a second tick that enters performWatchdogRespawn while the first is still
// in flight observes the flag and short-circuits before queuing.
describe('§1.4 — watchdog double-fire is suppressed', () => {
  beforeEach(() => {
    initAudioOut('null')
    __resetWatchdogStateForTests()
    __setPlaybackStateForTests('playing')
    __setContentRefForTests(STUB_CONTENT_REF)
  })

  afterEach(() => {
    __setKillMpvForTests(null)
    __setContentRefForTests(null)
    __resetWatchdogStateForTests()
  })

  it('a second concurrent performWatchdogRespawn observes watchdogRespawnInFlight and short-circuits', async () => {
    const killTimes: number[] = []
    __setKillMpvForTests(async () => { killTimes.push(Date.now()) })

    // Two concurrent respawn calls submitted in the same synchronous tick.
    // The first sets watchdogRespawnInFlight=true synchronously (before queue admit).
    // The second observes the flag and returns early.
    const first = __performWatchdogRespawnForTests(RESPAWN_DECISION)
    const second = __performWatchdogRespawnForTests(RESPAWN_DECISION)

    await Promise.allSettled([first, second])

    // Only one kill should have fired — the second tick aborted before queuing.
    expect(killTimes).toHaveLength(1)
  })
})

// §1.5 — covers specs/playback/spec.md scenario for the stale-snapshot guard:
// "playback_failed_to_start only if the start was still in `loading` when the
// spawn-timeout body actually runs (not based on a stale snapshot)."
describe('§1.5 — spawn-timeout body re-checks state inside the queue', () => {
  beforeEach(() => {
    initAudioOut('null')
    __resetWatchdogStateForTests()
    __setContentRefForTests(STUB_CONTENT_REF)
  })

  afterEach(() => {
    __setKillMpvForTests(null)
    __setContentRefForTests(null)
  })

  it('does NOT kill or transition to error when state has left loading by the time the body runs', async () => {
    // State has already transitioned past loading — e.g. a queued startPlayback
    // body completed between the setTimeout firing and the queue admitting the
    // teardown body.
    __setPlaybackStateForTests('playing')

    const killTimes: number[] = []
    __setKillMpvForTests(async () => { killTimes.push(Date.now()) })

    await __runSpawnTimeoutTeardownForTests()

    // Re-check inside the queue body short-circuits before kill, so no kill fires.
    expect(killTimes).toHaveLength(0)
    // State unchanged — the body did not transition to 'error' on stale data.
    // (We don't import getState here because the post-state-set seam is
    // sufficient: if transitionTo had fired we'd see kill having fired too.)
  })
})

// ── Respawn resumes on-demand content where it stalled ─────────────────────────
//
// 2026-09-13, More or Less w3ct9995: the orchestrator seeked to the 424 s resume
// point, mpv reported time-pos 424 while it buffered the new range, the watchdog
// read six seconds of no advance as a stall, and the respawn restarted the
// episode from 0 — right after the box had said "from 7 minutes in". The
// respawn must carry `--start=<last playback time>` for on-demand content, the
// same way a zone switch already does; live radio keeps rejoining the edge.

const ON_DEMAND_REF: ContentRef = {
  url: 'http://example.invalid/moreorless/w3ct9995.mp3',
  title: 'More or Less — Something',
  source: 'tier1',
  tier: 'tier1',
  programmeId: 'b006qshd',
  episodePid: 'w3ct9995',
}

describe('resumeStartOpts', () => {
  it('floors the position into --start for on-demand content', () => {
    expect(resumeStartOpts(ON_DEMAND_REF, 424.7)).toEqual({ startAtSeconds: 424 })
  })
  it('is empty for live radio HLS', () => {
    expect(resumeStartOpts({ url: URL, title: 'Radio 4', source: 'tier2', tier: 'tier2' }, 424)).toEqual({})
  })
  it('is empty when there is no usable position', () => {
    expect(resumeStartOpts(ON_DEMAND_REF, 0)).toEqual({})
    expect(resumeStartOpts(ON_DEMAND_REF, null)).toEqual({})
    expect(resumeStartOpts(ON_DEMAND_REF, Number.NaN)).toEqual({})
  })
})

describe('watchdog respawn resumes where it stalled', () => {
  beforeEach(() => {
    initAudioOut('null')
    __resetWatchdogStateForTests()
    __setPlaybackStateForTests('playing')
  })

  afterEach(() => {
    __setKillMpvForTests(null)
    __setContentRefForTests(null)
    __resetWatchdogStateForTests()
  })

  it('respawns on-demand content with --start at the last playback time', async () => {
    __setContentRefForTests(ON_DEMAND_REF)
    __setKillMpvForTests(async () => {})
    await __performWatchdogRespawnForTests({ ...RESPAWN_DECISION, lastPlaybackTime: 424 })
    expect(__lastSpawnOptsForTests()).toEqual({ startAtSeconds: 424 })
  })

  it('respawns live radio with no start position', async () => {
    __setContentRefForTests({ url: URL, title: 'Radio 4', source: 'tier2', tier: 'tier2' })
    __setKillMpvForTests(async () => {})
    await __performWatchdogRespawnForTests({ ...RESPAWN_DECISION, lastPlaybackTime: 424 })
    expect(__lastSpawnOptsForTests()).toEqual({})
  })
})

// ── Backoff retry while the content is still wanted ───────────────────────────
//
// .scratch/bbc-live-stall-recovery/01 (2026-09-23 Radio 4 incident): the
// watchdog respawned once into a still-dead network, then either errored on
// the second stall (one respawn per 30 s) or sat in `playing` forever with no
// playback-time. Decision: respawn again after 5 s, 10 s, 20 s, 30 s, then
// every 30 s while the stall persists; give up with playback_stalled_repeatedly
// 10 min after the first stall; "playing but no playback-time" for 10 s is a
// stall that feeds the same backoff.

const TICK_MS = 500

/** Tick every 500 ms from `from` to `to` (inclusive) with a frozen playback-time; collect decisions. */
function tickFrozen(
  tracker: ReturnType<typeof makeTracker>,
  from: number,
  to: number,
  pt: number | null,
  overrides: Partial<WatchdogObservation> = {},
): Array<{ at: number; d: WatchdogDecision }> {
  const out: Array<{ at: number; d: WatchdogDecision }> = []
  for (let t = from; t <= to; t += TICK_MS) {
    out.push({ at: t, d: evaluateWatchdogTick(obs(t, pt, overrides), tracker) })
  }
  return out
}

describe('evaluateWatchdogTick — backoff retry (bbc-live-stall-recovery/01)', () => {
  let tracker: ReturnType<typeof makeTracker>
  beforeEach(() => { tracker = makeTracker() })

  it('exposes the decided schedule constants', () => {
    expect(WATCHDOG_BACKOFF_MS).toEqual([5_000, 10_000, 20_000, 30_000])
    expect(WATCHDOG_NO_PLAYBACK_TIME_MS).toBe(10_000)
    expect(WATCHDOG_RETRY_CEILING_MS).toBe(600_000)
  })

  it('spaces respawns 5/10/20/30/30 s apart while the stall persists, consecutive counting up', () => {
    // A 2 s stall threshold keeps detection faster than the 5 s first step,
    // so the gaps are set by the backoff, not by detection time.
    const decisions = tickFrozen(tracker, 0, 200_000, 100.0, { stallThresholdMs: 2_000 })
    const respawns = decisions.filter((x) => x.d.kind === 'respawn')
    expect(respawns.length).toBeGreaterThanOrEqual(6)
    const times = respawns.slice(0, 6).map((x) => x.at)
    const gaps = times.slice(1).map((t, i) => t - times[i])
    expect(gaps).toEqual([5_000, 10_000, 20_000, 30_000, 30_000])
    expect(respawns.slice(0, 6).map((x) => (x.d as { consecutive: number }).consecutive)).toEqual([1, 2, 3, 4, 5, 6])
    // No error inside the ceiling.
    expect(decisions.some((x) => x.d.kind === 'error')).toBe(false)
  })

  it('returns backoff (not respawn, not error) while waiting out the gap', () => {
    const decisions = tickFrozen(tracker, 0, 9_000, 100.0, { stallThresholdMs: 2_000 })
    // First respawn at 2000; stall re-confirmed at 2500+2000 = 4500, but the
    // 5 s gap is not up until 7000.
    const at = (t: number) => decisions.find((x) => x.at === t)!.d.kind
    expect(at(2_000)).toBe('respawn')
    expect(at(4_500)).toBe('backoff')
    expect(at(6_500)).toBe('backoff')
    expect(at(7_000)).toBe('respawn')
  })

  it('treats playing with no playback-time for 10 s as a stall (fresh start)', () => {
    const decisions = tickFrozen(tracker, 0, 10_000, null)
    const at = (t: number) => decisions.find((x) => x.at === t)!.d
    expect(at(9_500).kind).toBe('no-advance-yet')
    const d = at(10_000)
    expect(d.kind).toBe('respawn')
    if (d.kind === 'respawn') {
      expect(d.stallMs).toBe(10_000)
      expect(d.consecutive).toBe(1)
    }
  })

  it('after a respawn, playing with playbackTime null for > 10 s is a stall, not no-advance-yet forever', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    expect(evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker).kind).toBe('respawn')
    // Respawned mpv enters `playing` but playback-time never arrives.
    const decisions = tickFrozen(tracker, STALL_MS + 500, STALL_MS + 500 + 10_000, null)
    const last = decisions[decisions.length - 1].d
    expect(decisions.slice(0, -1).every((x) => x.d.kind === 'no-advance-yet')).toBe(true)
    expect(last.kind).toBe('respawn')
    if (last.kind === 'respawn') {
      expect(last.consecutive).toBe(2)
      // No new position was ever reported: carry the stalled one so on-demand
      // content still resumes where it stalled.
      expect(last.lastPlaybackTime).toBe(100.0)
    }
  })

  it('playback advancing ends the episode: the next stall starts again at consecutive 1', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker) // respawn 1
    evaluateWatchdogTick(obs(STALL_MS + 500, 0.0), tracker) // anchor
    expect(evaluateWatchdogTick(obs(STALL_MS + 1_000, 0.6), tracker).kind).toBe('ok')
    expect(tracker.stallEpisode).toBeNull()
    // Freeze again straight away — no backoff wait, fresh count.
    const r = evaluateWatchdogTick(obs(STALL_MS + 1_000 + STALL_MS, 0.6), tracker)
    expect(r.kind).toBe('respawn')
    if (r.kind === 'respawn') expect(r.consecutive).toBe(1)
  })

  it('a content change ends the episode (different URL starts a fresh count)', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker) // respawn 1 on URL
    const other = { contentRefUrl: 'https://example.bbc.co.uk/live/radio6.m3u8' }
    evaluateWatchdogTick(obs(STALL_MS + 500, 5.0, other), tracker) // anchor
    const r = evaluateWatchdogTick(obs(STALL_MS + 500 + STALL_MS, 5.0, other), tracker)
    expect(r.kind).toBe('respawn')
    if (r.kind === 'respawn') expect(r.consecutive).toBe(1)
  })

  it('gives up with playback_stalled_repeatedly 10 min after the first stall, carrying the attempt count', () => {
    const decisions = tickFrozen(tracker, 0, STALL_MS + WATCHDOG_RETRY_CEILING_MS + 60_000, 100.0)
    const firstError = decisions.findIndex((x) => x.d.kind === 'error')
    expect(firstError).toBeGreaterThan(0)
    const { at, d } = decisions[firstError]
    // First stall at STALL_MS; ceiling measured from there.
    expect(at).toBe(STALL_MS + WATCHDOG_RETRY_CEILING_MS)
    const respawnCount = decisions.slice(0, firstError).filter((x) => x.d.kind === 'respawn').length
    expect(respawnCount).toBeGreaterThan(2)
    if (d.kind === 'error') {
      expect(d.reason).toBe('playback_stalled_repeatedly')
      expect(d.attempts).toBe(respawnCount)
      expect(d.consecutive).toBe(respawnCount + 1)
    }
    // Nothing respawns before the ceiling's error.
    expect(decisions.slice(firstError).filter((x) => x.d.kind === 'respawn')).toEqual([])
  })
})

describe('respawn ledger is reset by user intent (fresh /play, pause, stop)', () => {
  const LIVE_REF: ContentRef = { url: URL, title: 'Radio 4', source: 'tier2', tier: 'tier2' }

  function seedEpisode(): void {
    const t = __getWatchdogTrackerForTests()
    t.stallEpisode = { url: URL, firstStallMs: 1, lastRespawnMs: 1, attempts: 3, lastPlaybackTime: 100 }
  }

  beforeEach(() => {
    initAudioOut('null')
    __resetWatchdogStateForTests()
  })

  afterEach(() => {
    __setContentRefForTests(null)
    __resetWatchdogStateForTests()
  })

  it('a fresh /play of the same URL resets the ledger', async () => {
    seedEpisode()
    await startPlayback(LIVE_REF, 'null')
    expect(__getWatchdogTrackerForTests().stallEpisode).toBeNull()
  })

  it('a user pause suspends but does NOT reset the ledger (every wake sends /pause)', async () => {
    await startPlayback(LIVE_REF, 'null')
    seedEpisode()
    await pausePlayback()
    expect(__getWatchdogTrackerForTests().stallEpisode).toMatchObject({ attempts: 3 })
    await unpausePlayback()
    expect(__getWatchdogTrackerForTests().stallEpisode).toMatchObject({ attempts: 3 })
  })

  it('a user stop resets the ledger', async () => {
    await startPlayback(LIVE_REF, 'null')
    seedEpisode()
    await stopPlayback()
    expect(__getWatchdogTrackerForTests().stallEpisode).toBeNull()
  })
})

describe('give-up span carries the attempt count', () => {
  afterEach(() => {
    vi.restoreAllMocks()
    __setContentRefForTests(null)
  })

  it('emits resolver.mpv.respawn reason playback_stalled_repeatedly with attrs.attempts', async () => {
    __setContentRefForTests({ url: URL, title: 'Radio 4', source: 'tier2', tier: 'tier2' })
    const lines: string[] = []
    vi.spyOn(process.stderr, 'write').mockImplementation((chunk: any) => { lines.push(String(chunk)); return true })
    emitRespawnErrorSpan({
      kind: 'error', reason: 'playback_stalled_repeatedly', stallMs: 6000,
      lastPlaybackTime: 100, consecutive: 12, attempts: 11,
    })
    await new Promise((r) => setImmediate(r))
    // Parse the serialised line, as the log shipper would.
    const span = lines.map((l) => JSON.parse(l)).find((o) => o.stage === 'resolver.mpv.respawn')
    expect(span.attrs).toMatchObject({ reason: 'playback_stalled_repeatedly', consecutive: 12, attempts: 11 })
  })
})

// ── Terminal outcomes during an open stall episode feed the backoff ──────────

describe('evaluateTerminalDuringEpisode (pure)', () => {
  let tracker: ReturnType<typeof makeTracker>
  beforeEach(() => { tracker = makeTracker() })

  it('is none without an open episode', () => {
    expect(evaluateTerminalDuringEpisode(tracker, URL, 1_000).kind).toBe('none')
  })

  it('is none when the episode belongs to other content', () => {
    tracker.stallEpisode = { url: 'other', firstStallMs: 0, lastRespawnMs: 0, attempts: 1, lastPlaybackTime: 5 }
    expect(evaluateTerminalDuringEpisode(tracker, URL, 1_000).kind).toBe('none')
  })

  it('schedules the next respawn at the next backoff step after the previous respawn', () => {
    tracker.stallEpisode = { url: URL, firstStallMs: 0, lastRespawnMs: 1_000, attempts: 1, lastPlaybackTime: 5 }
    const d = evaluateTerminalDuringEpisode(tracker, URL, 3_000)
    expect(d).toMatchObject({ kind: 'respawn-after', delayMs: 3_000, consecutive: 2, lastPlaybackTime: 5 })
    expect(tracker.stallEpisode).toMatchObject({ attempts: 2, lastRespawnMs: 6_000 })
    // Next step is 10 s after that respawn.
    const d2 = evaluateTerminalDuringEpisode(tracker, URL, 7_000)
    expect(d2).toMatchObject({ kind: 'respawn-after', delayMs: 9_000, consecutive: 3 })
  })

  it('gives up at the ceiling with the attempt count', () => {
    tracker.stallEpisode = { url: URL, firstStallMs: 0, lastRespawnMs: 590_000, attempts: 7, lastPlaybackTime: 5 }
    const d = evaluateTerminalDuringEpisode(tracker, URL, WATCHDOG_RETRY_CEILING_MS)
    expect(d).toMatchObject({ kind: 'error', reason: 'playback_stalled_repeatedly', attempts: 7, consecutive: 8 })
  })
})

describe('no-playback-time stall resumes on-demand content at the spawn start position', () => {
  it('falls back to the spawn --start when no playback-time was ever seen', () => {
    const tracker = makeTracker()
    let last: WatchdogDecision = { kind: 'ok' }
    for (let t = 0; t <= 10_000; t += 500) {
      last = evaluateWatchdogTick(obs(t, null, { contentRefUrl: ON_DEMAND_REF.url, spawnStartSeconds: 424 }), tracker)
    }
    expect(last.kind).toBe('respawn')
    if (last.kind === 'respawn') {
      expect(last.lastPlaybackTime).toBe(424)
      expect(resumeStartOpts(ON_DEMAND_REF, last.lastPlaybackTime)).toEqual({ startAtSeconds: 424 })
    }
  })
})

describe('terminal exits during an open stall episode feed the backoff', () => {
  const LIVE_REF: ContentRef = { url: URL, title: 'Radio 4', source: 'tier2', tier: 'tier2' }

  function seedOpenEpisode(overrides: Record<string, number> = {}): void {
    const now = Date.now()
    __getWatchdogTrackerForTests().stallEpisode = {
      url: URL, firstStallMs: now, lastRespawnMs: now, attempts: 1, lastPlaybackTime: 100, ...overrides,
    }
  }

  beforeEach(() => {
    initAudioOut('null')
    __resetWatchdogStateForTests()
    __setContentRefForTests(LIVE_REF)
  })

  afterEach(() => {
    vi.restoreAllMocks()
    __setKillMpvForTests(null)
    __resetWatchdogStateForTests()
    __setContentRefForTests(null)
  })

  it('without an open episode, an mpv exit is still playback_exited (unchanged)', () => {
    __setPlaybackStateForTests('playing')
    handleMpvExit(2)
    expect(getState().state).toBe('error')
    expect(getState().error?.message).toContain('mpv exited unexpectedly')
    expect(__hasPendingBackoffRespawnForTests()).toBe(false)
  })

  it('without an open episode, a spawn timeout is still playback_failed_to_start (unchanged)', async () => {
    __setPlaybackStateForTests('loading')
    __setKillMpvForTests(async () => {})
    await __runSpawnTimeoutTeardownForTests()
    expect(getState().state).toBe('error')
    expect(getState().error?.message).toContain('did not start playback')
    expect(__hasPendingBackoffRespawnForTests()).toBe(false)
  })

  it('an mpv exit during an open episode schedules a backoff respawn instead of error', () => {
    seedOpenEpisode()
    __setPlaybackStateForTests('playing')
    handleMpvExit(2)
    expect(getState().state).toBe('loading')
    expect(__hasPendingBackoffRespawnForTests()).toBe(true)
    expect(__getWatchdogTrackerForTests().stallEpisode).toMatchObject({ attempts: 2 })
  })

  it('a spawn timeout during an open episode schedules a backoff respawn instead of error', async () => {
    seedOpenEpisode()
    __setPlaybackStateForTests('loading')
    const kills: number[] = []
    __setKillMpvForTests(async () => { kills.push(1) })
    await __runSpawnTimeoutTeardownForTests()
    expect(kills).toHaveLength(1)
    expect(getState().state).toBe('loading')
    expect(__hasPendingBackoffRespawnForTests()).toBe(true)
  })

  it('a failed respawn during an open episode schedules a backoff respawn instead of error', async () => {
    seedOpenEpisode()
    __setPlaybackStateForTests('playing')
    __setKillMpvForTests(async () => { throw new Error('boom') })
    await __performWatchdogRespawnForTests(RESPAWN_DECISION)
    expect(getState().state).toBe('loading')
    expect(__hasPendingBackoffRespawnForTests()).toBe(true)
  })

  it.each([
    ['idle-active property', { event: 'property-change', name: 'idle-active', data: true }],
    ['eof-reached property', { event: 'property-change', name: 'eof-reached', data: true }],
    ['idle-active event', { event: 'idle-active', data: true }],
  ])('an mpv %s end during an open episode schedules a backoff respawn instead of stopped', (_n, msg) => {
    seedOpenEpisode()
    __setPlaybackStateForTests('playing')
    parseMpvMessages(JSON.stringify(msg) + '\n')
    expect(getState().state).toBe('loading')
    expect(__hasPendingBackoffRespawnForTests()).toBe(true)
  })

  it('without an open episode, an mpv idle-active end is still stopped (unchanged)', () => {
    __setPlaybackStateForTests('playing')
    parseMpvMessages(JSON.stringify({ event: 'property-change', name: 'idle-active', data: true }) + '\n')
    expect(getState().state).toBe('stopped')
  })

  it('a duplicate terminal signal for the same failed attempt books only one respawn', () => {
    seedOpenEpisode()
    __setPlaybackStateForTests('playing')
    handleMpvExit(2)
    handleMpvExit(2)
    expect(__getWatchdogTrackerForTests().stallEpisode).toMatchObject({ attempts: 2 })
  })

  it('a booked respawn that fires after the episode ended (stop won the queue) does nothing', async () => {
    seedOpenEpisode({ lastRespawnMs: Date.now() - 5_000 })
    __setPlaybackStateForTests('playing')
    const kills: number[] = []
    __setKillMpvForTests(async () => { kills.push(1) })
    let release!: () => void
    const held = __playbackSerialForTests(() => new Promise<void>((r) => { release = r }))
    handleMpvExit(2) // books with delay 0
    await vi.waitFor(() => expect(__hasPendingBackoffRespawnForTests()).toBe(false)) // fired, now queued
    __getWatchdogTrackerForTests().stallEpisode = null // the user's stop ended the episode first
    release()
    await held
    await new Promise((r) => setTimeout(r, 50))
    expect(kills).toEqual([])
  })

  it('past the ceiling an exit ends in playback_stalled_repeatedly', () => {
    seedOpenEpisode({ firstStallMs: Date.now() - WATCHDOG_RETRY_CEILING_MS - 1 })
    __setPlaybackStateForTests('playing')
    handleMpvExit(2)
    expect(getState().state).toBe('error')
    expect(getState().error?.message).toContain('playback_stalled_repeatedly')
    expect(__hasPendingBackoffRespawnForTests()).toBe(false)
  })

  it('a user stop cancels the pending backoff respawn', async () => {
    seedOpenEpisode()
    __setPlaybackStateForTests('playing')
    handleMpvExit(2)
    expect(__hasPendingBackoffRespawnForTests()).toBe(true)
    await stopPlayback()
    expect(__hasPendingBackoffRespawnForTests()).toBe(false)
  })

  it('a fresh /play cancels the pending backoff respawn', async () => {
    seedOpenEpisode()
    __setPlaybackStateForTests('playing')
    handleMpvExit(2)
    await startPlayback(LIVE_REF, 'null')
    expect(__hasPendingBackoffRespawnForTests()).toBe(false)
  })

  it('the scheduled respawn fires through the respawn path with the exit reason and next consecutive', async () => {
    // Previous respawn 5 s ago: the next step is due now.
    seedOpenEpisode({ lastRespawnMs: Date.now() - 5_000 })
    __setPlaybackStateForTests('playing')
    __setKillMpvForTests(async () => {})
    const lines: string[] = []
    vi.spyOn(process.stderr, 'write').mockImplementation((chunk: any) => { lines.push(String(chunk)); return true })
    handleMpvExit(2)
    await vi.waitFor(() => {
      const span = lines.map((l) => { try { return JSON.parse(l) } catch { return {} } })
        .find((o) => o.stage === 'resolver.mpv.respawn')
      expect(span?.attrs).toMatchObject({ reason: 'exited', consecutive: 2 })
    }, { timeout: 5_000 })
    await vi.waitFor(() => expect(getState().state).toBe('playing'), { timeout: 5_000 })
    expect(__hasPendingBackoffRespawnForTests()).toBe(false)
  })
})
