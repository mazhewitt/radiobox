/**
 * Unit tests for the live-shim proactive reopen logic (tasks 5.1–5.4).
 *
 * Tests use the existing seams to avoid spawning real mpv:
 *   __setPlaybackStateForTests  — put the state machine in a known state
 *   __setContentRefForTests     — set currentContentRef
 *   __setKillMpvForTests        — intercept kill calls
 *   __setSendIpcCommandForTests — intercept IPC commands
 *   __triggerHandlePlaybackTimeChangeForTests  — fire the time-pos handler
 *   __triggerHandleEofReachedForTests          — fire the eof-reached handler
 *   __performLiveShimReopenForTests            — direct access to reopen body
 *   __getLiveShimReopenInFlightForTests        — read the in-flight flag
 *   __resetLiveShimReopenStateForTests         — clean up between tests
 */
import { beforeEach, afterEach, describe, it, expect } from 'vitest'
import {
  initAudioOut,
  __setPlaybackStateForTests,
  __setContentRefForTests,
  type ContentRef,
} from '../../src/playback.js'
import { __setKillMpvForTests } from '../../src/mpvProcess.js'
import {
  __setSendIpcCommandForTests,
} from '../../src/mpvIpc.js'
import {
  __triggerHandlePlaybackTimeChangeForTests,
  __triggerHandleDurationChangeForTests,
  __triggerHandleEofReachedForTests,
} from '../../src/mpvEvents.js'
import {
  __setProbeMasterReachableForTests,
  __performLiveShimReopenForTests,
  __getLiveShimReopenInFlightForTests,
  __resetLiveShimReopenStateForTests,
} from '../../src/liveShimReopen.js'

// ── Fixture content refs ──────────────────────────────────────────────────────

const LIVE_SHIM_REF: ContentRef = {
  url: 'http://127.0.0.1:3001/live-shim/bbc_radio_fourfm.m3u8',
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
}

const AOD_REF: ContentRef = {
  url: 'https://podcast.example.com/episode.mp3',
  title: 'My Podcast',
  source: 'tier1',
  // no tier2 + no .m3u8 → isLiveRadioHls = false
}

// ── 6-hour shim duration (typical snapshot) ──────────────────────────────────
const SHIM_DURATION = 5400  // 90 minutes (still triggers same logic)

// ── Setup ─────────────────────────────────────────────────────────────────────

beforeEach(() => {
  initAudioOut('null')
  __resetLiveShimReopenStateForTests()
  __setKillMpvForTests(null)
  __setSendIpcCommandForTests(null)
  __setContentRefForTests(null)
  // Bypass the HEAD pre-check; tests don't have network access.
  __setProbeMasterReachableForTests(async () => true)
})

afterEach(() => {
  __resetLiveShimReopenStateForTests()
  __setKillMpvForTests(null)
  __setSendIpcCommandForTests(null)
  __setContentRefForTests(null)
  __setProbeMasterReachableForTests(null)
})

// ── Test 1: Trigger fires at threshold ────────────────────────────────────────

describe('maybeTriggerLiveShimReopen — fires when remaining < REOPEN_THRESHOLD_S', () => {
  it('fires a reopen when time-pos is within 30s of duration on a live-shim ref', async () => {
    const killTimes: number[] = []
    __setKillMpvForTests(async () => { killTimes.push(Date.now()) })
    __setSendIpcCommandForTests(async () => {})

    __setContentRefForTests(LIVE_SHIM_REF)
    __setPlaybackStateForTests('playing')

    // Set duration via the handler, then mediaTime 30s before end (well below 45s threshold)
    __triggerHandleDurationChangeForTests(SHIM_DURATION)
    __triggerHandlePlaybackTimeChangeForTests(SHIM_DURATION - 30)

    // Allow the reopen to run (it goes through playbackSerial)
    await new Promise<void>((resolve) => setTimeout(resolve, 50))

    // Expect kill to have fired (reopen body executed)
    expect(killTimes.length).toBeGreaterThanOrEqual(1)
  })
})

// ── Test 2: Trigger does NOT fire when user is rewound ────────────────────────

describe('maybeTriggerLiveShimReopen — does NOT fire when user is far behind live', () => {
  it('does not trigger reopen when remaining >> REOPEN_THRESHOLD_S (user rewound)', async () => {
    const killTimes: number[] = []
    __setKillMpvForTests(async () => { killTimes.push(Date.now()) })

    __setContentRefForTests(LIVE_SHIM_REF)
    __setPlaybackStateForTests('playing')

    // duration=5400, mediaTime=2700 → remaining=2700 (way above 45s threshold)
    __triggerHandleDurationChangeForTests(5400)
    __triggerHandlePlaybackTimeChangeForTests(2700)

    await new Promise<void>((resolve) => setTimeout(resolve, 50))

    expect(killTimes).toHaveLength(0)
  })
})

// ── Test 3: Trigger does NOT fire for non-live (AOD) ─────────────────────────

describe('maybeTriggerLiveShimReopen — does NOT fire for AOD content', () => {
  it('ignores near-EOF for a podcast contentRef (isLiveRadioHls=false)', async () => {
    const killTimes: number[] = []
    __setKillMpvForTests(async () => { killTimes.push(Date.now()) })

    __setContentRefForTests(AOD_REF)
    __setPlaybackStateForTests('playing')

    // 30s remaining on a 60-minute podcast — would fire for live, must not here
    __triggerHandleDurationChangeForTests(3600)
    __triggerHandlePlaybackTimeChangeForTests(3570)

    await new Promise<void>((resolve) => setTimeout(resolve, 50))

    expect(killTimes).toHaveLength(0)
  })
})

// ── Test 4: In-flight guard prevents double execution ─────────────────────────

describe('liveShimReopenInFlight guard — prevents double reopen', () => {
  it('a second concurrent performLiveShimReopen observes liveShimReopenInFlight and short-circuits', async () => {
    const killTimes: number[] = []
    __setKillMpvForTests(async () => {
      killTimes.push(Date.now())
      // Simulate a slow kill so the second call sees the flag still set
      await new Promise<void>((r) => setTimeout(r, 40))
    })
    __setSendIpcCommandForTests(async () => {})

    __setContentRefForTests(LIVE_SHIM_REF)
    __setPlaybackStateForTests('playing')

    // Two concurrent calls — first sets in-flight flag, second should short-circuit
    const first = __performLiveShimReopenForTests('auto_swap')
    const second = __performLiveShimReopenForTests('auto_swap')

    await Promise.allSettled([first, second])

    // Only one kill should have fired
    expect(killTimes).toHaveLength(1)
  })
})

// ── Test 5: EOF retry path ────────────────────────────────────────────────────

describe('handleEofReached — retries live-shim reopen on stale-edge EOF', () => {
  it('triggers performLiveShimReopen instead of transitioning to stopped when EOF fires near live edge', async () => {
    const killTimes: number[] = []
    __setKillMpvForTests(async () => { killTimes.push(Date.now()) })
    __setSendIpcCommandForTests(async () => {})

    __setContentRefForTests(LIVE_SHIM_REF)
    __setPlaybackStateForTests('playing')

    // Set up state: duration and mediaTime within REOPEN_THRESHOLD_S of each other
    __triggerHandleDurationChangeForTests(5400)
    __triggerHandlePlaybackTimeChangeForTests(5400 - 10)  // 10s remaining

    // Fire EOF
    __triggerHandleEofReachedForTests(true)

    // Allow reopen to start
    await new Promise<void>((resolve) => setTimeout(resolve, 50))

    // State should NOT be 'stopped' (reopen should have been triggered)
    expect(killTimes.length).toBeGreaterThanOrEqual(1)
  })
})

// ── Test 6: EOF on non-live (AOD) → transitions to stopped ──────────────────

describe('handleEofReached — transitions to stopped for AOD content', () => {
  it('transitions to stopped on EOF for a podcast (non live-shim) contentRef', async () => {
    const killTimes: number[] = []
    __setKillMpvForTests(async () => { killTimes.push(Date.now()) })

    __setContentRefForTests(AOD_REF)
    __setPlaybackStateForTests('playing')

    // EOF fires for a podcast (near end, but non-live)
    __triggerHandleDurationChangeForTests(3600)
    __triggerHandlePlaybackTimeChangeForTests(3595)

    __triggerHandleEofReachedForTests(true)

    await new Promise<void>((resolve) => setTimeout(resolve, 50))

    // No kill from reopen (stopped state transition, not reopen)
    expect(killTimes).toHaveLength(0)
  })
})

// ── Test 7: In-flight flag resets after reopen completes ─────────────────────

describe('liveShimReopenInFlight — resets after reopen completes', () => {
  it('is false after a successful reopen so subsequent reopens can fire', async () => {
    __setSendIpcCommandForTests(async () => {})
    __setKillMpvForTests(async () => {})
    __setContentRefForTests(LIVE_SHIM_REF)
    __setPlaybackStateForTests('playing')

    expect(__getLiveShimReopenInFlightForTests()).toBe(false)
    await __performLiveShimReopenForTests('auto_swap')
    expect(__getLiveShimReopenInFlightForTests()).toBe(false)
  })
})

// ── Test 8: Rapid trigger calls in one synchronous tick collapse to one reopen ─

describe('maybeTriggerLiveShimReopen — synchronous burst is coalesced', () => {
  it('rapid time-pos updates in the same tick produce exactly one kill', async () => {
    const killTimes: number[] = []
    __setKillMpvForTests(async () => { killTimes.push(Date.now()) })
    __setSendIpcCommandForTests(async () => {})

    __setContentRefForTests(LIVE_SHIM_REF)
    __setPlaybackStateForTests('playing')

    __triggerHandleDurationChangeForTests(SHIM_DURATION)
    // Five synchronous time-pos updates near-EOF — mirrors mpv's
    // multiple-events-per-message-batch behavior in parseMpvMessages.
    for (let i = 0; i < 5; i++) {
      __triggerHandlePlaybackTimeChangeForTests(SHIM_DURATION - 30 + i * 0.1)
    }

    await new Promise<void>((resolve) => setTimeout(resolve, 50))
    expect(killTimes).toHaveLength(1)
  })
})
