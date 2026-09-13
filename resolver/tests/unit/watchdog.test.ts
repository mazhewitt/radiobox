import { describe, it, expect, beforeEach, afterEach } from 'vitest'
import {
  evaluateWatchdogTick,
  WATCHDOG_RATE_LIMIT_MS,
  WATCHDOG_MIN_DELTA_S,
  type WatchdogObservation,
  type WatchdogDecision,
  __resetWatchdogStateForTests,
} from '../../src/watchdog.js'
import { __performWatchdogRespawnForTests } from '../../src/watchdogRespawn.js'
import {
  initAudioOut,
  __playbackSerialForTests,
  __setPlaybackStateForTests,
  __setContentRefForTests,
  type ContentRef,
} from '../../src/playback.js'
import { __runSpawnTimeoutTeardownForTests, __lastSpawnOptsForTests, resumeStartOpts } from '../../src/spawnPlayback.js'
import { __setKillMpvForTests } from '../../src/mpvProcess.js'

const URL = 'https://example.bbc.co.uk/live/radio4.m3u8'
const STALL_MS = 6000

function makeTracker() {
  return {
    lastAdvancingPlaybackTime: null as number | null,
    lastAdvanceWallMs: null as number | null,
    recentRespawnsByUrl: new Map<string, number[]>(),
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
    // Recorded under the rate-limit ledger.
    expect(tracker.recentRespawnsByUrl.get(URL)).toEqual([STALL_MS])
    // Anchors reset so the next tick starts a fresh stall window.
    expect(tracker.lastAdvancingPlaybackTime).toBeNull()
    expect(tracker.lastAdvanceWallMs).toBeNull()
  })

  it('a second stall within 30s yields an error transition (no second respawn)', () => {
    // First stall → respawn at t=STALL_MS
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    const respawn = evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker)
    expect(respawn.kind).toBe('respawn')

    // After the respawn the underlying stream came back briefly...
    evaluateWatchdogTick(obs(STALL_MS + 200, 100.0), tracker) // first sample after reset
    evaluateWatchdogTick(obs(STALL_MS + 700, 100.6), tracker) // ok

    // ... then froze again. Second stall lands at t=STALL_MS+700+STALL_MS,
    // which is well inside the 30s window from the first respawn (STALL_MS).
    evaluateWatchdogTick(obs(STALL_MS + 1200, 100.6), tracker) // anchor
    const second = evaluateWatchdogTick(
      obs(STALL_MS + 1200 + STALL_MS, 100.6),
      tracker,
    )
    expect(second.kind).toBe('error')
    if (second.kind === 'error') {
      expect(second.reason).toBe('playback_stalled_repeatedly')
      expect(second.consecutive).toBe(2)
    }
  })

  it('after the rate-limit window expires, a new stall is allowed to respawn again', () => {
    evaluateWatchdogTick(obs(0, 100.0), tracker)
    evaluateWatchdogTick(obs(STALL_MS, 100.0), tracker) // respawn at t=6000

    // Jump well past the 30s rate-limit window. Stream is healthy meanwhile.
    const farFuture = WATCHDOG_RATE_LIMIT_MS + 10_000
    evaluateWatchdogTick(obs(farFuture, 200.0), tracker) // re-anchor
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
