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
  __seekPlaybackBodyForTests,
  __setGetMpvPropertyForTests,
  __setSendIpcCommandForTests,
  __setPlaybackStateForTests,
  initAudioOut,
} from '../../src/playback.js'

// ── Helpers ───────────────────────────────────────────────────────────────────

type IpcCommand = Record<string, unknown>

function makeMpvPropertyStub(valueMap: Record<string, unknown>): (property: string) => Promise<unknown> {
  return async (property: string) => valueMap[property] ?? null
}

beforeEach(() => {
  initAudioOut('null')
  // Put the state machine in 'playing' so seekPlaybackBody doesn't short-circuit
  __setPlaybackStateForTests('playing')
  // Restore real implementations between tests so stubs don't bleed
  __setGetMpvPropertyForTests(null)
  __setSendIpcCommandForTests(null)
})

// ── Test 1: Pre-check refuses when request exceeds demuxer-cache-time ─────────

describe('seekPlaybackBody — pre-check refuses out-of-buffer seek', () => {
  it('returns seek_out_of_buffer without calling sendIpcCommand when cache headroom < requested', async () => {
    const sentCommands: IpcCommand[] = []
    __setGetMpvPropertyForTests(makeMpvPropertyStub({ 'demuxer-cache-time': 1000 }))
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(3000, 'relative_back_from_live')

    expect(result).toEqual({
      ok: false,
      error: { kind: 'seek_out_of_buffer', bufferedS: 1000 },
    })
    // No seek IPC command should have been issued
    expect(sentCommands.filter((c) => Array.isArray((c as any).command) && (c as any).command[0] === 'seek')).toHaveLength(0)
  })
})

// ── Test 2: Pre-check passes and seek succeeds ────────────────────────────────

describe('seekPlaybackBody — pre-check passes, seek succeeds', () => {
  it('calls sendIpcCommand with seek -3000 relative and returns ok=true with rewoundS', async () => {
    const sentCommands: IpcCommand[] = []
    let callCount = 0
    __setGetMpvPropertyForTests(async (property: string) => {
      if (property === 'demuxer-cache-time') return 4000
      if (property === 'playback-time') {
        callCount++
        // First call: before seek (position 5000), second call: after seek (position 2000)
        return callCount === 1 ? 5000 : 2000
      }
      return null
    })
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(3000, 'relative_back_from_live')

    expect(result).toEqual({ ok: true, rewoundS: 3000 })
    const seekCmd = sentCommands.find((c) => Array.isArray((c as any).command) && (c as any).command[0] === 'seek')
    expect(seekCmd).toBeDefined()
    expect((seekCmd as any).command).toEqual(['seek', -3000, 'relative'])
  })
})

// ── Test 3: Pre-check passes but post-check clamps (mpv lied) ────────────────

describe('seekPlaybackBody — post-check clamps when mpv under-delivered', () => {
  it('restores to live edge and returns seek_out_of_buffer when actual rewind < 80% of requested', async () => {
    const sentCommands: IpcCommand[] = []
    let callCount = 0
    __setGetMpvPropertyForTests(async (property: string) => {
      if (property === 'demuxer-cache-time') return 4000 // pre-check passes
      if (property === 'playback-time') {
        callCount++
        // before=5000, after=4000 (only rewound 1000 of 3000 → 33% < 80%)
        return callCount === 1 ? 5000 : 4000
      }
      return null
    })
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(3000, 'relative_back_from_live')

    expect(result).toEqual({
      ok: false,
      error: { kind: 'seek_out_of_buffer', bufferedS: 1000 },
    })

    // Should have issued the original seek AND the live-edge restore
    const seekCmds = sentCommands.filter((c) => Array.isArray((c as any).command) && (c as any).command[0] === 'seek')
    // First seek: the attempt
    expect(seekCmds[0]).toBeDefined()
    expect((seekCmds[0] as any).command).toEqual(['seek', -3000, 'relative'])
    // Second seek: live-edge restore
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

// ── Test 5 (Blocking 3): getMpvProperty resolves null on "property unavailable" ─

describe('seekPlaybackBody — getMpvProperty returns null on property unavailable', () => {
  it('falls through to seek attempt when getMpvProperty resolves null (property unavailable)', async () => {
    const sentCommands: IpcCommand[] = []
    let callCount = 0
    // Simulate getMpvProperty returning null (as it will after Blocking 3 fix for "property unavailable")
    __setGetMpvPropertyForTests(async (property: string) => {
      if (property === 'demuxer-cache-time') return null // unknown headroom
      if (property === 'playback-time') {
        callCount++
        return callCount === 1 ? 5000 : 2000
      }
      return null
    })
    __setSendIpcCommandForTests(async (cmd: IpcCommand) => { sentCommands.push(cmd) })

    const result = await __seekPlaybackBodyForTests(3000, 'relative_back_from_live')

    // When cache headroom is null, seekPlaybackBody should proceed optimistically
    expect(result.ok).toBe(true)
    const seekCmd = sentCommands.find((c) => Array.isArray((c as any).command) && (c as any).command[0] === 'seek')
    expect(seekCmd).toBeDefined()
  })
})
