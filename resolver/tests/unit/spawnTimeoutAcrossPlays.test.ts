import { EventEmitter } from 'node:events'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

/**
 * `.scratch/bbc-live-stall-recovery/03` critic finding: a /play that replaces a
 * still-`loading` mpv (the WW fallback after a failed UK attempt) must not be
 * torn down by the PREVIOUS spawn's 15 s spawn-to-playing timer. Real
 * startPlayback + real spawn timer under fake timers; only the mpv child is a
 * double (no IPC socket exists, so connectIpc gives up after its retries).
 */

vi.mock('node:child_process', async (importOriginal) => {
  const actual = await importOriginal<typeof import('node:child_process')>()
  return {
    ...actual,
    spawn: vi.fn(() => {
      const child = new EventEmitter() as any
      child.exitCode = null
      child.signalCode = null
      const stream = () => Object.assign(new EventEmitter(), { setEncoding: () => {} })
      child.stdout = stream()
      child.stderr = stream()
      child.kill = vi.fn()
      return child
    }),
  }
})

import { startPlayback, getState, initAudioOut, type ContentRef } from '../../src/playback.js'
import { __setKillMpvForTests, __setMpvProcessForTests } from '../../src/mpvProcess.js'
import { clearSpawnTimeout } from '../../src/spawnPlayback.js'

const UK: ContentRef = { url: 'https://example.invalid/hls/uk/aks/bbc_radio_fourfm.m3u8', title: 'Radio 4', source: 'tier2', tier: 'tier2', stationId: 'bbc_radio_fourfm' }
const WW: ContentRef = { url: 'https://example.invalid/hls/nonuk/cfs/bbc_radio_fourfm.m3u8', title: 'Radio 4', source: 'tier2', tier: 'tier2', stationId: 'bbc_radio_fourfm' }

describe('spawn-to-playing timer across back-to-back plays', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    initAudioOut('alsa')
    __setKillMpvForTests(async () => { __setMpvProcessForTests(null) })
  })
  afterEach(() => {
    clearSpawnTimeout()
    __setKillMpvForTests(null)
    __setMpvProcessForTests(null)
    vi.useRealTimers()
  })

  it("the replaced spawn's timer does not kill the new one", async () => {
    const first = startPlayback(UK)
    // No mpv IPC socket exists: connectIpc gives up after 10 x 200 ms.
    await vi.advanceTimersByTimeAsync(2_100)
    await first
    expect(getState().state).toBe('loading')

    await vi.advanceTimersByTimeAsync(7_900)
    // Treat the UK child as already gone so startPlayback skips the 300 ms
    // settle (node:timers/promises is not faked); the stale timer is the same.
    const { spawn } = await import('node:child_process')
    ;(vi.mocked(spawn).mock.results[0].value as any).exitCode = 0
    const second = startPlayback(WW)
    await vi.advanceTimersByTimeAsync(2_500)
    await second
    expect(getState().state).toBe('loading')

    // UK's timer would have fired at 15 s.
    await vi.advanceTimersByTimeAsync(3_000)
    expect(getState().state).toBe('loading')

    // WW's own timer still works: 15 s after its spawn it fails the start.
    await vi.advanceTimersByTimeAsync(10_000)
    expect(getState().state).toBe('error')
  })
})
