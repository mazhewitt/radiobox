/**
 * Unit tests for /seek mode-swap branches added in the
 * live-radio-rewind-via-manifest-shim change (D9 — two-mode shim).
 *
 * Branches covered (task 6.3):
 *   - relative_back_from_live on shim URL → pure IPC seek, no kill+restart
 *   - live_edge on shim URL → swap to master, returns swapped:true
 *   - live_edge on master URL → no-op, returns swapped:false
 *   - live_edge when idle → returns no_active_live_playback
 *   - live_edge on non-live (no stationId) → returns no_active_live_playback
 *
 * The master → shim swap branch (relative_back_from_live on master URL) is
 * exercised in UTM integration testing (task 4.2 / 6.4); the unit-test seam
 * doesn't model startPlaybackBody's manifest fetch + duration-arrival wait.
 */
import { beforeEach, afterEach, describe, it, expect } from 'vitest'
import {
  __setContentRefForTests,
  __setPlaybackStateForTests,
  initAudioOut,
  type ContentRef,
} from '../../src/playback.js'
import { __setKillMpvForTests } from '../../src/mpvProcess.js'
import { __lastSpawnOptsForTests } from '../../src/spawnPlayback.js'
import { __seekPlaybackBodyForTests } from '../../src/seek.js'
import {
  __setSendIpcCommandForTests,
  __setGetMpvPropertyForTests,
} from '../../src/mpvIpc.js'
import {
  __triggerHandleDurationChangeForTests,
} from '../../src/mpvEvents.js'
import {
  __setProbeMasterReachableForTests,
  __resetLiveShimReopenStateForTests,
} from '../../src/liveShimReopen.js'

const SHIM_REF: ContentRef = {
  url: 'http://127.0.0.1:3000/live-shim/bbc_radio_fourfm.m3u8',
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
}

const MASTER_REF: ContentRef = {
  url: 'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.m3u8',
  title: 'BBC Radio 4',
  source: 'tier2',
  tier: 'tier2',
  stationId: 'bbc_radio_fourfm',
}

const ON_DEMAND_REF: ContentRef = {
  url: 'https://podcast.example.com/episode.mp3',
  title: 'My Podcast',
  source: 'tier1',
  tier: 'tier1',
}

beforeEach(() => {
  initAudioOut('null')
  __resetLiveShimReopenStateForTests()
  __setKillMpvForTests(null)
  __setSendIpcCommandForTests(null)
  __setGetMpvPropertyForTests(null)
  __setContentRefForTests(null)
  __setProbeMasterReachableForTests(async () => true)
})

afterEach(() => {
  __resetLiveShimReopenStateForTests()
  __setKillMpvForTests(null)
  __setSendIpcCommandForTests(null)
  __setGetMpvPropertyForTests(null)
  __setContentRefForTests(null)
  __setProbeMasterReachableForTests(null)
})

// ── relative_back_from_live on shim URL: pure IPC seek, no kill ─────────────

describe('seekPlaybackBody — relative_back_from_live on shim is a pure IPC seek', () => {
  it('does not kill mpv when already on the shim URL; issues seek IPC and returns rewoundS', async () => {
    let killed = false
    __setKillMpvForTests(async () => { killed = true })
    const ipc: any[] = []
    __setSendIpcCommandForTests(async (cmd) => { ipc.push(cmd) })
    // VOD-shaped: seekable=true, time-pos=21500 (near live edge of shim)
    __setGetMpvPropertyForTests(async (p: string) => {
      if (p === 'seekable') return true
      if (p === 'time-pos') return 21500
      return null
    })
    __setContentRefForTests(SHIM_REF)
    __setPlaybackStateForTests('playing')

    const r = await __seekPlaybackBodyForTests(1800, 'relative_back_from_live')

    expect(r).toEqual({ ok: true, rewoundS: 1800 })
    expect(killed).toBe(false)
    const seekCmd = ipc.find(c => Array.isArray(c.command) && c.command[0] === 'seek')
    expect(seekCmd).toBeDefined()
    expect(seekCmd.command).toEqual(['seek', -1800, 'relative'])
  })

  it('refuses with seek_out_of_buffer when position exceeds time-pos headroom', async () => {
    let killed = false
    __setKillMpvForTests(async () => { killed = true })
    const ipc: any[] = []
    __setSendIpcCommandForTests(async (cmd) => { ipc.push(cmd) })
    __setGetMpvPropertyForTests(async (p: string) => {
      if (p === 'seekable') return true
      if (p === 'time-pos') return 100  // only 100s of backward room
      return null
    })
    __setContentRefForTests(SHIM_REF)
    __setPlaybackStateForTests('playing')

    const r = await __seekPlaybackBodyForTests(1800, 'relative_back_from_live')

    expect(r).toEqual({ ok: false, error: { kind: 'seek_out_of_buffer', bufferedS: 100 } })
    expect(killed).toBe(false)
    const seekCmd = ipc.find(c => Array.isArray(c.command) && c.command[0] === 'seek')
    expect(seekCmd).toBeUndefined()
  })
})

// ── live_edge on shim URL: swap to master ────────────────────────────────────

describe('seekPlaybackBody — live_edge on shim swaps to master URL', () => {
  it('kills mpv and returns swapped:true when currently on the shim URL', async () => {
    const killCalls: Array<'SIGTERM' | 'SIGKILL'> = []
    __setKillMpvForTests(async (sig) => { killCalls.push(sig) })
    __setSendIpcCommandForTests(async () => {})
    __setContentRefForTests(SHIM_REF)
    __setPlaybackStateForTests('playing')

    const r = await __seekPlaybackBodyForTests(undefined, 'live_edge')

    expect(r.ok).toBe(true)
    expect(r.swapped).toBe(true)
    expect(killCalls).toContain('SIGTERM')
  })
})

// ── live_edge on master URL: no-op ───────────────────────────────────────────

describe('seekPlaybackBody — live_edge on master URL is a no-op', () => {
  it('does not kill mpv and returns swapped:false', async () => {
    let killed = false
    __setKillMpvForTests(async () => { killed = true })
    __setSendIpcCommandForTests(async () => {})
    __setContentRefForTests(MASTER_REF)
    __setPlaybackStateForTests('playing')

    const r = await __seekPlaybackBodyForTests(undefined, 'live_edge')

    expect(r).toEqual({ ok: true, swapped: false })
    expect(killed).toBe(false)
  })
})

// ── live_edge when idle: no_active_live_playback ─────────────────────────────

describe('seekPlaybackBody — live_edge when idle returns no_active_live_playback', () => {
  it('returns error.kind no_active_live_playback when state is idle', async () => {
    __setContentRefForTests(null)
    __setPlaybackStateForTests('idle')

    const r = await __seekPlaybackBodyForTests(undefined, 'live_edge')

    expect(r.ok).toBe(false)
    expect(r.error?.kind).toBe('no_active_live_playback')
  })
})

// ── live_edge on non-live (no stationId) ─────────────────────────────────────

describe('seekPlaybackBody — live_edge on non-live content returns no_active_live_playback', () => {
  it('returns error.kind no_active_live_playback when current ref is on-demand (no stationId)', async () => {
    __setContentRefForTests(ON_DEMAND_REF)
    __setPlaybackStateForTests('playing')

    const r = await __seekPlaybackBodyForTests(undefined, 'live_edge')

    expect(r.ok).toBe(false)
    expect(r.error?.kind).toBe('no_active_live_playback')
  })
})

// ── relative_back_from_live on master URL: master→shim swap + absolute seek ──

describe('seekPlaybackBody — relative_back_from_live on master URL swaps to shim and seeks', () => {
  it('kills mpv, restarts on shim URL positioned position_s before its end, with no seek IPC', { timeout: 10_000 }, async () => {
    const killCalls: Array<'SIGTERM' | 'SIGKILL'> = []
    __setKillMpvForTests(async (sig) => { killCalls.push(sig) })
    const ipc: any[] = []
    __setSendIpcCommandForTests(async (cmd) => { ipc.push(cmd) })
    __setGetMpvPropertyForTests(async () => null)
    __setContentRefForTests(MASTER_REF)
    __setPlaybackStateForTests('playing')

    // The swap body waits WATCHDOG_RESPAWN_SETTLE_MS (1500ms) before calling
    // startPlaybackBody, which resets duration. After startPlaybackBody it
    // polls every 100ms for duration. Fire the property update at ~1700ms so
    // it lands inside the poll loop, after the reset.
    setTimeout(() => __triggerHandleDurationChangeForTests(21600), 1700)

    const r = await __seekPlaybackBodyForTests(1800, 'relative_back_from_live')

    // Success envelope reports the swap and rewoundS = min(positionS, duration).
    // The target rides on the spawn (--start=-1800), so no seek IPC is sent.
    expect(r.ok).toBe(true)
    expect(r.swapped).toBe(true)
    expect(r.rewoundS).toBe(1800)
    expect(killCalls).toContain('SIGTERM')
    expect(__lastSpawnOptsForTests()).toMatchObject({ startFromEndSeconds: 1800 })
    const seekCmd = ipc.find(c => Array.isArray(c.command) && c.command[0] === 'seek')
    expect(seekCmd).toBeUndefined()
  })
})
