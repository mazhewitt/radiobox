import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { __resetWatchdogStateForTests, type WatchdogDecision } from '../../src/watchdog.js'
import { __performWatchdogRespawnForTests } from '../../src/watchdogRespawn.js'
import {
  initAudioOut,
  __playbackSerialForTests,
  __setPlaybackStateForTests,
  __setContentRefForTests,
  duckPlayback,
  pausePlayback,
  stopPlayback,
  getState,
  setNullAudioPlaybackActive,
  type ContentRef,
} from '../../src/playback.js'
import { __runSpawnTimeoutTeardownForTests } from '../../src/spawnPlayback.js'
import { __setKillMpvForTests, __setMpvProcessForTests } from '../../src/mpvProcess.js'
import { __setSendIpcCommandForTests } from '../../src/mpvIpc.js'
import { __resetVolumeStateForTests } from '../../src/volume.js'

// The existing §1.1/§1.2 cases in watchdog.test.ts hold the queue with a
// generic op. These drive the real duck / pause / stop bodies through the
// sendIpcCommand and killMpv seams: a fake mpv whose socket is closed by the
// kill, so an IPC call after the kill fails the way a real one would.

const CONTENT_REF: ContentRef = {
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

async function waitFor(cond: () => boolean, what: string, timeoutMs = 5000): Promise<void> {
  const deadline = Date.now() + timeoutMs
  while (!cond()) {
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`)
    await new Promise<void>((r) => setTimeout(r, 2))
  }
}

/** Ordered event log plus a fake mpv whose IPC socket closes on kill. */
function installFakeMpv() {
  const events: string[] = []
  const ipcErrors: string[] = []
  let socketOpen = true
  let releaseFirstIpc: (() => void) | null = null
  let firstIpcHeld = false
  const fakeMpv = { exitCode: null as number | null }
  __setMpvProcessForTests(fakeMpv)

  __setSendIpcCommandForTests(async (cmd) => {
    const name = String((cmd.command as unknown[])[0])
    if (!socketOpen) {
      const msg = 'IPC command failed: socket closed'
      ipcErrors.push(msg)
      throw new Error(msg)
    }
    events.push(`ipc:${name}:start`)
    if (!firstIpcHeld) {
      firstIpcHeld = true
      await new Promise<void>((r) => { releaseFirstIpc = r })
    }
    if (!socketOpen) {
      const msg = 'IPC command failed: write EPIPE'
      ipcErrors.push(msg)
      throw new Error(msg)
    }
    events.push(`ipc:${name}:end`)
  })
  __setKillMpvForTests(async () => {
    events.push('kill')
    socketOpen = false
    fakeMpv.exitCode = 0
  })
  return {
    events,
    ipcErrors,
    isHolding: () => releaseFirstIpc !== null,
    release: () => { releaseFirstIpc?.() },
  }
}

function captureLogs() {
  const lines: string[] = []
  const spies = [
    vi.spyOn(console, 'log').mockImplementation((...a) => { lines.push(a.map(String).join(' ')) }),
    vi.spyOn(console, 'warn').mockImplementation((...a) => { lines.push(a.map(String).join(' ')) }),
    vi.spyOn(console, 'error').mockImplementation((...a) => { lines.push(a.map(String).join(' ')) }),
  ]
  const origWrite = process.stdout.write.bind(process.stdout)
  const origErr = process.stderr.write.bind(process.stderr)
  process.stdout.write = ((chunk: unknown, ...rest: unknown[]) => {
    lines.push(String(chunk))
    return (origWrite as (...x: unknown[]) => boolean)(chunk, ...rest)
  }) as typeof process.stdout.write
  process.stderr.write = ((chunk: unknown, ...rest: unknown[]) => {
    lines.push(String(chunk))
    return (origErr as (...x: unknown[]) => boolean)(chunk, ...rest)
  }) as typeof process.stderr.write
  return {
    lines,
    restore: () => {
      spies.forEach((s) => s.mockRestore())
      process.stdout.write = origWrite
      process.stderr.write = origErr
    },
  }
}

function resetAll() {
  __setKillMpvForTests(null)
  __setSendIpcCommandForTests(null)
  __setMpvProcessForTests(null)
  __setContentRefForTests(null)
  __resetWatchdogStateForTests()
}

describe('watchdog respawn vs a real duck body mid-sendIpcCommand', () => {
  beforeEach(() => {
    initAudioOut('null')
    setNullAudioPlaybackActive(false)
    __resetWatchdogStateForTests()
    __resetVolumeStateForTests()
    __setPlaybackStateForTests('playing')
    __setContentRefForTests(CONTENT_REF)
  })
  afterEach(resetAll)

  // spec: playback/duck-during-watchdog-respawn-does-not-surface-an-ipc-on-closed-socket-error
  it('duck IPC completes before the respawn kill and no closed-socket IPC error is logged', async () => {
    const mpv = installFakeMpv()
    const logs = captureLogs()
    try {
      const duck = duckPlayback(12)
      await waitFor(mpv.isHolding, 'duck body to be mid-sendIpcCommand')
      const respawn = __performWatchdogRespawnForTests(RESPAWN_DECISION)
      // Give the respawn every chance to jump the queue while the duck is held.
      await waitFor(() => mpv.events.includes('ipc:set_property:start'), 'duck ipc start')
      expect(mpv.events).not.toContain('kill')
      mpv.release()
      const [duckResult] = await Promise.all([duck, respawn])

      expect(duckResult.ducked).toBe(true)
      expect(mpv.events.slice(0, 3)).toEqual(['ipc:set_property:start', 'ipc:set_property:end', 'kill'])
      expect(mpv.ipcErrors).toEqual([])
      const joined = logs.lines.join('\n')
      expect(joined).not.toContain('IPC command failed: write EPIPE')
      expect(joined).not.toContain('IPC command failed: socket closed')
    } finally {
      logs.restore()
    }
  })
})

describe('watchdog respawn vs a real in-flight pause body', () => {
  beforeEach(() => {
    initAudioOut('null')
    setNullAudioPlaybackActive(false)
    __resetWatchdogStateForTests()
    __setPlaybackStateForTests('playing')
    __setContentRefForTests(CONTENT_REF)
  })
  afterEach(resetAll)

  // spec: playback/watchdog-respawn-waits-for-an-in-flight-pause-body
  it('respawn kills only after the pause body returns and the final state is coherent', async () => {
    const mpv = installFakeMpv()
    const pause = pausePlayback()
    await waitFor(mpv.isHolding, 'pause body to be past its first await')
    const respawn = __performWatchdogRespawnForTests(RESPAWN_DECISION)
    await waitFor(() => mpv.events.length > 0, 'pause ipc start')
    expect(mpv.events).not.toContain('kill')

    // The pause body ends with a 200 ms wait for mpv's property event after its
    // IPC call; a kill that waited for the body lands at least that long after
    // the IPC returned (a lower bound, so load can only make it later).
    let firstKillMs: number | null = null
    __setKillMpvForTests(async () => {
      firstKillMs ??= Date.now()
      mpv.events.push('kill')
    })
    const releasedMs = Date.now()
    mpv.release()
    await Promise.all([pause, respawn])

    // startPlaybackBody also clears any old mpv, so the respawn may kill twice;
    // the first kill is the one that must wait for the pause body.
    expect(mpv.events.slice(0, 3)).toEqual(['ipc:set_property:start', 'ipc:set_property:end', 'kill'])
    expect(firstKillMs! - releasedMs).toBeGreaterThanOrEqual(195)
    expect(mpv.ipcErrors).toEqual([])
    // Pause submitted first, respawn second: the respawn's start wins.
    expect(['paused', 'playing']).toContain(getState().state)
    expect(getState().state).toBe('playing')
  })
})

describe('spawn-to-playing timeout teardown vs a real stop body', () => {
  beforeEach(() => {
    initAudioOut('null')
    setNullAudioPlaybackActive(false)
    __resetWatchdogStateForTests()
    __setPlaybackStateForTests('loading')
    __setContentRefForTests(CONTENT_REF)
  })
  afterEach(resetAll)

  // spec: playback/spawn-to-playing-timeout-teardown-runs-through-the-queue
  it('waits for the stop body, does not kill under it, and does not fail-to-start once stop left loading', async () => {
    const fakeMpv = { exitCode: null as number | null }
    __setMpvProcessForTests(fakeMpv)
    const kills: string[] = []
    let releaseStopKill: (() => void) | null = null
    __setKillMpvForTests(async () => {
      if (releaseStopKill === null && kills.length === 0) {
        kills.push('stop-kill:start')
        await new Promise<void>((r) => { releaseStopKill = r })
        kills.push('stop-kill:end')
        fakeMpv.exitCode = 0
        return
      }
      kills.push('teardown-kill')
    })

    const stop = stopPlayback()
    await waitFor(() => releaseStopKill !== null, 'stop body to be using mpvProcess')
    const teardown = __runSpawnTimeoutTeardownForTests()
    await waitFor(() => kills.length > 0, 'stop kill')
    expect(kills).toEqual(['stop-kill:start'])
    releaseStopKill!()
    await Promise.all([stop, teardown])

    expect(kills).toEqual(['stop-kill:start', 'stop-kill:end'])
    expect(getState().state).toBe('idle')
    expect(getState().error).toBeUndefined()
  })

  // spec: playback/spawn-to-playing-timeout-teardown-runs-through-the-queue
  it('surfaces playback_failed_to_start when still loading once the queued teardown runs', async () => {
    const kills: number[] = []
    __setKillMpvForTests(async () => { kills.push(Date.now()) })
    let release: (() => void) | null = null
    let heldDone = false
    const held = __playbackSerialForTests(async () => {
      await new Promise<void>((r) => { release = r })
      heldDone = true
    })
    const teardown = __runSpawnTimeoutTeardownForTests()
    await waitFor(() => release !== null, 'held op running')
    expect(kills).toHaveLength(0)
    release!()
    await Promise.all([held, teardown])

    expect(heldDone).toBe(true)
    expect(kills).toHaveLength(1)
    expect(getState().state).toBe('error')
    expect(getState().error?.message).toBe('mpv did not start playback within 15s')
  })
})
