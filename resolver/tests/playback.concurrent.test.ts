/**
 * Concurrency contract test for the playback serial queue.
 *
 * BUG BEING CAPTURED (red phase — Group 1)
 * =========================================
 * `startPlayback` and `stopPlayback` are wrapped in `playbackSerial`, which
 * guarantees operations complete in submission order. The other four mutating
 * functions — `pausePlayback`, `unpausePlayback`, `duckPlayback`,
 * `restorePlayback` — bypass the queue entirely.
 *
 * `playbackSerial` works by chaining `.then()` calls:
 *
 *   result = tail.then(() => fn())   // always adds one microtask tick
 *
 * Even when `fn()` is synchronous (as in null-audio mode), the `.then()`
 * wrapper means a queued operation resolves one microtask later than a
 * concurrent unqueued operation submitted at the same time. This makes
 * ordering observable without spawning real mpv:
 *
 *   Submit concurrently: [startPlayback (queued), pausePlayback (NOT queued)]
 *   Today (bug):  pausePlayback resolves first  → resolution order ≠ submission order
 *   After fix:    startPlayback resolves first  → resolution order == submission order
 *
 * These tests assert the CORRECT (post-fix) behavior — i.e., that operations
 * complete in submission order. They FAIL today (red) because the un-wrapped
 * functions bypass `playbackSerial` and resolve ahead of the queued operations.
 * They PASS after Group 3 wraps all four functions in `playbackSerial`.
 *
 * FAILURE MODE TODAY
 * ==================
 * Each ordering test will fail with an assertion like:
 *   Expected: "start"   (first submitted, should resolve first)
 *   Received: "pause"   (bypasses queue, resolves ahead of queued start)
 *
 * This proves the queue invariant is broken for the four un-wrapped functions.
 */

import { beforeEach, describe, expect, it } from 'vitest'
import {
  initAudioOut,
  startPlayback,
  stopPlayback,
  pausePlayback,
  unpausePlayback,
  duckPlayback,
  restorePlayback,
  getState,
  __playbackSerialForTests,
} from '../src/playback.js'
import { __resetVolumeStateForTests } from '../src/volume.js'

const STUB_REF = {
  url: 'http://example.invalid/x.m3u8',
  title: 'test',
  source: 'tier2',
}

beforeEach(() => {
  initAudioOut('null')
  __resetVolumeStateForTests()
})

describe('playback serial queue — all mutating operations run in submission order', () => {
  /**
   * Core invariant: when two operations are submitted concurrently, the one
   * submitted first should complete first (serial queue == FIFO ordering).
   *
   * Mechanism: `playbackSerial` wraps each call in `.then()`, adding one
   * microtask delay. Un-wrapped calls have no such delay, so they resolve
   * before the wrapped call completes. By racing a wrapped (start) against
   * un-wrapped (pause) operation and recording which resolved first, we can
   * detect the missing queue.
   *
   * FAILS today because pausePlayback bypasses the queue and resolves before
   * startPlayback (even though start was submitted first). After Group 3,
   * pausePlayback is also queued and resolves in submission order (after start).
   */
  it('startPlayback resolves before pausePlayback when submitted first', async () => {
    // First call: put the module into playing state so pause has something to act on.
    await startPlayback(STUB_REF)

    const resolutionOrder: string[] = []

    // Submit concurrently in the same synchronous block — no await between them.
    // start is submitted first; the serial queue should ensure it resolves first.
    const startP = startPlayback(STUB_REF).then(() => { resolutionOrder.push('start') })
    const pauseP = pausePlayback().then(() => { resolutionOrder.push('pause') })

    await Promise.allSettled([startP, pauseP])

    // Serial queue contract: submission order = resolution order.
    // start was submitted first → must resolve first.
    expect(resolutionOrder[0]).toBe('start')
    expect(resolutionOrder[1]).toBe('pause')
  })

  it('startPlayback resolves before unpausePlayback when submitted first', async () => {
    // Put module into paused state.
    await startPlayback(STUB_REF)
    await pausePlayback()

    const resolutionOrder: string[] = []

    const startP = startPlayback(STUB_REF).then(() => { resolutionOrder.push('start') })
    const unpauseP = unpausePlayback().then(() => { resolutionOrder.push('unpause') })

    await Promise.allSettled([startP, unpauseP])

    expect(resolutionOrder[0]).toBe('start')
    expect(resolutionOrder[1]).toBe('unpause')
  })

  it('startPlayback resolves before duckPlayback when submitted first', async () => {
    await startPlayback(STUB_REF)

    const resolutionOrder: string[] = []

    const startP = startPlayback(STUB_REF).then(() => { resolutionOrder.push('start') })
    const duckP = duckPlayback(20).then(() => { resolutionOrder.push('duck') })

    await Promise.allSettled([startP, duckP])

    expect(resolutionOrder[0]).toBe('start')
    expect(resolutionOrder[1]).toBe('duck')
  })

  it('startPlayback resolves before restorePlayback when submitted first', async () => {
    await startPlayback(STUB_REF)

    const resolutionOrder: string[] = []

    const startP = startPlayback(STUB_REF).then(() => { resolutionOrder.push('start') })
    const restoreP = restorePlayback().then(() => { resolutionOrder.push('restore') })

    await Promise.allSettled([startP, restoreP])

    expect(resolutionOrder[0]).toBe('start')
    expect(resolutionOrder[1]).toBe('restore')
  })

  it('all six operations settle without error or invalid state (smoke)', async () => {
    // Fire a broad mix of concurrent operations — ensure nothing throws or
    // leaves the module in an invalid state even when racing.
    const results = await Promise.allSettled([
      startPlayback(STUB_REF),
      stopPlayback(),
      pausePlayback(),
      unpausePlayback(),
      duckPlayback(20),
      restorePlayback(),
      startPlayback(STUB_REF),
      pausePlayback(),
      duckPlayback(6),
      restorePlayback(),
    ])

    // No operation should produce an unhandled rejection.
    const rejected = results.filter(r => r.status === 'rejected')
    expect(rejected).toHaveLength(0)

    // Final state must be one of the valid playback states.
    const finalState = getState().state
    expect(['idle', 'stopped', 'playing', 'paused']).toContain(finalState)
  })
})

describe('playback serial queue — invariant tests', () => {
  // spec: playback/queue-admits-at-most-one-in-flight-operation
  it('never has more than one body in-flight under concurrent load', async () => {
    // Submit 10 callbacks, each of which increments an inFlight counter,
    // yields to the microtask queue (proving real async interleaving is
    // possible), then asserts inFlight <= 1 before decrementing.
    //
    // A fake (fn) => Promise.resolve().then(fn) queue allows multiple bodies
    // to begin executing concurrently because each body's first synchronous
    // prefix runs before any of them yields — so after all ten are queued,
    // all ten enter simultaneously and maxInFlight spikes well above 1.
    // The real tail-chaining queue prevents this: the next body doesn't start
    // until the previous tail promise (which includes the body's own async
    // work) has resolved.
    let inFlight = 0
    let maxInFlight = 0

    const tasks = Array.from({ length: 10 }, () =>
      __playbackSerialForTests(async () => {
        inFlight++
        if (inFlight > maxInFlight) maxInFlight = inFlight
        // Real yield — lets the event loop service other pending microtasks.
        await Promise.resolve()
        expect(inFlight).toBeLessThanOrEqual(1)
        inFlight--
      })
    )

    await Promise.all(tasks)
    expect(maxInFlight).toBe(1)
  })

  // spec: playback/rejection-of-one-queued-callback-does-not-block-subsequent-callbacks
  it('releases the lock when a callback rejects so subsequent callers proceed', async () => {
    // First submission rejects with a sentinel error.
    // Second submission (concurrent) must still resolve — the queue must not
    // deadlock after a rejection.
    const SENTINEL_ERROR = new Error('sentinel-rejection')
    const SENTINEL_VALUE = Symbol('sentinel-value')

    const first = __playbackSerialForTests<never>(() => Promise.reject(SENTINEL_ERROR))
    const second = __playbackSerialForTests<symbol>(() => Promise.resolve(SENTINEL_VALUE))

    await expect(first).rejects.toThrow('sentinel-rejection')
    await expect(second).resolves.toBe(SENTINEL_VALUE)
  })
})
