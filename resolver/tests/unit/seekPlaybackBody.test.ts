/**
 * Unit tests for seekPlaybackBody — the buffer-detection and IPC seek logic.
 * Tests Blocking 2 findings from the playback-control-skip-volume critic fix.
 *
 * These tests call seekPlaybackBody directly via the __seekPlaybackBodyForTests
 * seam, injecting stubs for getMpvProperty and sendIpcCommand so IPC is never
 * required. The playbackSerial queue is bypassed intentionally: we're testing
 * the body logic, not the serialization invariant (that's covered by
 * playback.concurrent.test.ts).
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import {
  __setContentRefForTests,
  __setPlaybackStateForTests,
  initAudioOut,
} from '../../src/playback.js'
import { __seekPlaybackBodyForTests } from '../../src/seek.js'
import {
  __setSendIpcCommandForTests,
  __setGetMpvPropertyForTests,
} from '../../src/mpvIpc.js'

// ── Helpers ───────────────────────────────────────────────────────────────────

type IpcCommand = Record<string, unknown>

beforeEach(() => {
  initAudioOut('null')
  // Put the state machine in 'playing' so seekPlaybackBody doesn't short-circuit
  __setPlaybackStateForTests('playing')
  // Restore real implementations between tests so stubs don't bleed
  __setGetMpvPropertyForTests(null)
  __setSendIpcCommandForTests(null)
  __setContentRefForTests(null)
})

// ── Helper: build a getMpvProperty stub that returns seekable-ranges + time-pos
// in the shape the new pre-check consumes (demuxer-cache-state object). ───────

function makeRangePropertyStub(opts: {
  ranges: Array<{ start: number, end: number }>
  timePos: number
  // playback-time returned on each call in order; falls back to last when exhausted
  playbackTimes?: number[]
}): (property: string) => Promise<unknown> {
  let playbackCall = 0
  return async (property: string) => {
    if (property === 'demuxer-cache-state') return { 'seekable-ranges': opts.ranges }
    if (property === 'time-pos') return opts.timePos
    if (property === 'playback-time') {
      const times = opts.playbackTimes ?? [opts.timePos]
      const v = times[playbackCall] ?? times[times.length - 1]
      playbackCall++
      return v
    }
    return null
  }
}

// ── Test 1: Pre-check refuses when target exceeds seekable-ranges headroom ────

describe('seekPlaybackBody — pre-check refuses out-of-buffer seek', () => {
  // spec: playback/pre-check-refuses-a-seek-beyond-seekable-ranges
  it('returns seek_out_of_buffer without calling sendIpcCommand when seekable-range headroom < requested', async () => {
    const sentCommands: IpcCommand[] = []
    // time-pos 1000, seekable-ranges [0, 1500] → 1000s of backward room available
    __setGetMpvPropertyForTests(makeRangePropertyStub({
      ranges: [{ start: 0, end: 1500 }],
      timePos: 1000,
    }))
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(3000, 'relative_back_from_live')

    expect(result).toEqual({
      ok: false,
      error: { kind: 'seek_out_of_buffer', bufferedS: 1000 },
    })
    expect(sentCommands.filter((c) => Array.isArray((c as any).command) && (c as any).command[0] === 'seek')).toHaveLength(0)
  })
})

// ── Test 2: Pre-check passes (rewind-shim shape: 6h range, deep seek allowed) ─

describe('seekPlaybackBody — pre-check passes for a shim-shaped range, seek succeeds', () => {
  // spec: playback/pre-check-passes-for-a-seek-within-seekable-ranges
  it('treats a 6h seekable-range as enough for a 3000s rewind and issues the seek', async () => {
    const sentCommands: IpcCommand[] = []
    // Mirrors the live-shim case: ~6h range, currently 30s past the start.
    __setGetMpvPropertyForTests(makeRangePropertyStub({
      ranges: [{ start: 0, end: 21600 }],
      timePos: 21570, // 30s before the live edge
      playbackTimes: [21570, 18570], // before=21570, after=18570 → rewound 3000s
    }))
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(3000, 'relative_back_from_live')

    expect(result).toEqual({ ok: true, rewoundS: 3000 })
    const seekCmd = sentCommands.find((c) => Array.isArray((c as any).command) && (c as any).command[0] === 'seek')
    expect(seekCmd).toBeDefined()
    expect((seekCmd as any).command).toEqual(['seek', -3000, 'relative'])
  })

  it('AOD case: episode-duration range behaves identically to today (seek within episode succeeds)', async () => {
    const sentCommands: IpcCommand[] = []
    // 60-minute episode, currently at 30min; want to seek 5min back.
    __setGetMpvPropertyForTests(makeRangePropertyStub({
      ranges: [{ start: 0, end: 3600 }],
      timePos: 1800,
      playbackTimes: [1800, 1500],
    }))
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(300, 'relative_back_from_live')

    expect(result).toEqual({ ok: true, rewoundS: 300 })
  })
})

// ── Test 3: Pre-check passes but post-check clamps (mpv lied) ────────────────

describe('seekPlaybackBody — post-check clamps when mpv under-delivered', () => {
  it('restores to live edge and returns seek_out_of_buffer when actual rewind < 80% of requested', async () => {
    const sentCommands: IpcCommand[] = []
    // pre-check sees plenty of room, but mpv only rewinds 1000 of 3000.
    __setGetMpvPropertyForTests(makeRangePropertyStub({
      ranges: [{ start: 0, end: 6000 }],
      timePos: 5000,
      playbackTimes: [5000, 4000],
    }))
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(3000, 'relative_back_from_live')

    expect(result).toEqual({
      ok: false,
      error: { kind: 'seek_out_of_buffer', bufferedS: 1000 },
    })

    const seekCmds = sentCommands.filter((c) => Array.isArray((c as any).command) && (c as any).command[0] === 'seek')
    expect(seekCmds[0]).toBeDefined()
    expect((seekCmds[0] as any).command).toEqual(['seek', -3000, 'relative'])
    expect(seekCmds[1]).toBeDefined()
    expect((seekCmds[1] as any).command).toEqual(['seek', 0, 'absolute-percent+exact'])
  })
})

// ── Test 4: Absolute seek success ─────────────────────────────────────────────

describe('seekPlaybackBody — absolute seek', () => {
  it('calls sendIpcCommand with seek 0 absolute and returns ok=true with positionS', async () => {
    const sentCommands: IpcCommand[] = []
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(0, 'absolute')

    expect(result).toEqual({ ok: true, positionS: 0 })
    expect(sentCommands).toHaveLength(1)
    expect((sentCommands[0] as any).command).toEqual(['seek', 0, 'absolute'])
  })
})

// ── add-time-based-seek: relative_on_demand mode ─────────────────────────────

describe('seekPlaybackBody — relative_on_demand', () => {
  it('clamps at end and signals clamped="end" when target >= duration', async () => {
    const sentCommands: IpcCommand[] = []
    // on-demand contentRef (no stationId)
    __setContentRefForTests({
      url: 'https://example.invalid/ondemand.m3u8',
      title: 'Test Episode',
      source: 'tier3',
    } as any)
    __setGetMpvPropertyForTests(async (prop: string) => {
      if (prop === 'time-pos') return 1700
      if (prop === 'duration') return 1800
      return null
    })
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(undefined, 'relative_on_demand', 300)

    expect(result.ok).toBe(true)
    expect(result.clamped).toBe('end')
    // target = clamp(2000, 0, 1798) = 1798
    expect(result.positionS).toBe(1798)
    const seekCmd = sentCommands.find((c) => Array.isArray((c as any).command) && (c as any).command[0] === 'seek')
    expect((seekCmd as any).command).toEqual(['seek', 1798, 'absolute'])
  })

  it('clamps at begin when target < 0', async () => {
    __setContentRefForTests({
      url: 'https://example.invalid/ondemand.m3u8',
      title: 'Test Episode',
      source: 'tier3',
    } as any)
    __setGetMpvPropertyForTests(async (prop: string) => {
      if (prop === 'time-pos') return 60
      if (prop === 'duration') return 1800
      return null
    })
    __setSendIpcCommandForTests(async () => {})

    const result = await __seekPlaybackBodyForTests(undefined, 'relative_on_demand', -300)

    expect(result.ok).toBe(true)
    expect(result.clamped).toBe('begin')
    expect(result.positionS).toBe(0)
  })

  it('mid-episode forward seek returns clamped=null and correct position', async () => {
    __setContentRefForTests({
      url: 'https://example.invalid/ondemand.m3u8',
      title: 'Test Episode',
      source: 'tier3',
    } as any)
    __setGetMpvPropertyForTests(async (prop: string) => {
      if (prop === 'time-pos') return 600
      if (prop === 'duration') return 1800
      return null
    })
    __setSendIpcCommandForTests(async () => {})

    const result = await __seekPlaybackBodyForTests(undefined, 'relative_on_demand', 300)

    expect(result.ok).toBe(true)
    expect(result.clamped).toBeNull()
    expect(result.positionS).toBe(900)
  })

  it('returns wrong_kind when current content is live', async () => {
    __setContentRefForTests({
      url: 'https://a.files.bbci.co.uk/ms6/live/.../bbc_radio_fourfm.m3u8',
      title: 'Radio 4',
      source: 'tier2',
      stationId: 'bbc_radio_fourfm',
    } as any)

    const result = await __seekPlaybackBodyForTests(undefined, 'relative_on_demand', -180)

    expect(result.ok).toBe(false)
    expect(result.error?.kind).toBe('wrong_kind')
    expect(result.error?.expected).toBe('on_demand')
  })

  it('returns no_active_playback when state is idle', async () => {
    __setPlaybackStateForTests('idle')

    const result = await __seekPlaybackBodyForTests(undefined, 'relative_on_demand', -180)

    expect(result.ok).toBe(false)
    expect(result.error?.kind).toBe('no_active_playback')
  })
})

// ── add-time-based-seek: relative_within_buffer mode ─────────────────────────

describe('seekPlaybackBody — relative_within_buffer', () => {
  it('forward inside buffer on shim: returns status="seeked"', async () => {
    const sentCommands: IpcCommand[] = []
    __setContentRefForTests({
      url: 'http://127.0.0.1:9090/live-shim/bbc_radio_fourfm.m3u8',
      title: 'Radio 4',
      source: 'tier2',
      stationId: 'bbc_radio_fourfm',
    } as any)
    __setGetMpvPropertyForTests(async (prop: string) => {
      if (prop === 'demuxer-cache-state') return { 'seekable-ranges': [{ start: 0, end: 21600 }] }
      if (prop === 'time-pos') return 10000
      return null
    })
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(undefined, 'relative_within_buffer', 60)

    expect(result.ok).toBe(true)
    expect(result.status).toBe('seeked')
    const seekCmd = sentCommands.find((c) => Array.isArray((c as any).command) && (c as any).command[0] === 'seek')
    expect((seekCmd as any).command).toEqual(['seek', 60, 'relative'])
  })

  it('forward at edge on master: returns status="at_live_edge" without IPC', async () => {
    const sentCommands: IpcCommand[] = []
    __setContentRefForTests({
      url: 'https://a.files.bbci.co.uk/ms6/live/.../bbc_radio_fourfm.m3u8',
      title: 'Radio 4',
      source: 'tier2',
      stationId: 'bbc_radio_fourfm',
    } as any)
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(undefined, 'relative_within_buffer', 60)

    expect(result.ok).toBe(true)
    expect(result.status).toBe('at_live_edge')
    const seekCmds = sentCommands.filter((c) => Array.isArray((c as any).command) && (c as any).command[0] === 'seek')
    expect(seekCmds).toHaveLength(0)
  })

  it('rewind inside buffer: delegates to relative_back_from_live and returns status="seeked"', async () => {
    const sentCommands: IpcCommand[] = []
    __setContentRefForTests({
      url: 'http://127.0.0.1:9090/live-shim/bbc_radio_fourfm.m3u8',
      title: 'Radio 4',
      source: 'tier2',
      stationId: 'bbc_radio_fourfm',
    } as any)
    __setGetMpvPropertyForTests(async (prop: string) => {
      if (prop === 'demuxer-cache-state') return { 'seekable-ranges': [{ start: 0, end: 21600 }] }
      if (prop === 'time-pos') return 10000
      if (prop === 'playback-time') return 10000
      if (prop === 'seekable') return false
      return null
    })
    let pbCall = 0
    __setGetMpvPropertyForTests(async (prop: string) => {
      if (prop === 'demuxer-cache-state') return { 'seekable-ranges': [{ start: 0, end: 21600 }] }
      if (prop === 'time-pos') return 10000
      if (prop === 'playback-time') {
        pbCall++
        return pbCall === 1 ? 10000 : 9700
      }
      if (prop === 'seekable') return false
      return null
    })
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(undefined, 'relative_within_buffer', -300)

    expect(result.ok).toBe(true)
    expect(result.status).toBe('seeked')
  })

  it('returns no_active_live_playback when not playing live', async () => {
    __setContentRefForTests({
      url: 'https://example.invalid/ondemand.m3u8',
      title: 'Test Episode',
      source: 'tier3',
    } as any)

    const result = await __seekPlaybackBodyForTests(undefined, 'relative_within_buffer', 60)

    expect(result.ok).toBe(false)
    expect(result.error?.kind).toBe('no_active_live_playback')
  })
})

// ── Test 5 (Blocking 3): getMpvProperty resolves null on "property unavailable" ─

describe('seekPlaybackBody — getMpvProperty returns null on property unavailable', () => {
  it('falls through to seek attempt when demuxer-cache-state is null (property unavailable)', async () => {
    const sentCommands: IpcCommand[] = []
    let callCount = 0
    __setGetMpvPropertyForTests(async (property: string) => {
      if (property === 'demuxer-cache-state') return null
      if (property === 'time-pos') return null
      if (property === 'playback-time') {
        callCount++
        return callCount === 1 ? 5000 : 2000
      }
      return null
    })
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(3000, 'relative_back_from_live')

    expect(result.ok).toBe(true)
    const seekCmd = sentCommands.find((c) => Array.isArray((c as any).command) && (c as any).command[0] === 'seek')
    expect(seekCmd).toBeDefined()
  })
})
