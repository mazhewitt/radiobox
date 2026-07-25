import { describe, it, expect } from 'vitest'
import {
  evaluateFirstPlayingSnapshot,
  FIRST_PLAYING_MIN_DELTA,
} from '../../src/firstPlaying.js'

describe('evaluateFirstPlayingSnapshot (first-playing readiness gate)', () => {
  it('returns satisfied once two playback-time samples are >= 0.5s apart', () => {
    const tracker = { firstSample: null as number | null }

    const first = evaluateFirstPlayingSnapshot({ state: 'playing', mediaTime: 10.0 }, tracker)
    expect(first.kind).toBe('pending')
    expect(tracker.firstSample).toBe(10.0)

    const stillBelow = evaluateFirstPlayingSnapshot({ state: 'playing', mediaTime: 10.3 }, tracker)
    expect(stillBelow.kind).toBe('pending')

    const satisfied = evaluateFirstPlayingSnapshot({ state: 'playing', mediaTime: 10.5 }, tracker)
    expect(satisfied.kind).toBe('satisfied')
    expect(satisfied).toMatchObject({ kind: 'satisfied' })
  })

  it('respects the configured minimum delta', () => {
    const tracker = { firstSample: null as number | null }
    evaluateFirstPlayingSnapshot({ state: 'playing', mediaTime: 0 }, tracker)
    const result = evaluateFirstPlayingSnapshot({
      state: 'playing',
      mediaTime: FIRST_PLAYING_MIN_DELTA,
    }, tracker)
    expect(result.kind).toBe('satisfied')
  })

  it('returns pending forever when playback-time is frozen', () => {
    const tracker = { firstSample: null as number | null }
    evaluateFirstPlayingSnapshot({ state: 'playing', mediaTime: 5.0 }, tracker)
    for (let i = 0; i < 10; i++) {
      const r = evaluateFirstPlayingSnapshot({ state: 'playing', mediaTime: 5.0 }, tracker)
      expect(r.kind).toBe('pending')
    }
  })

  it('does NOT satisfy on `state: playing` alone with no playback-time', () => {
    // mpv flips core-idle to false (driving state→playing) before any segment
    // has actually played. The old gate accepted this; the new one must not.
    const tracker = { firstSample: null as number | null }
    const r = evaluateFirstPlayingSnapshot({ state: 'playing', mediaTime: undefined }, tracker)
    expect(r.kind).toBe('pending')
  })

  it('does NOT satisfy on a single non-null playback-time sample', () => {
    // The spec is explicit: "SHALL NOT be satisfied solely by … the existence
    // of a non-null playback-time value".
    const tracker = { firstSample: null as number | null }
    const r = evaluateFirstPlayingSnapshot({ state: 'playing', mediaTime: 7.5 }, tracker)
    expect(r.kind).toBe('pending')
    expect(tracker.firstSample).toBe(7.5)
  })

  it('treats `state: error` as a terminal short-circuit', () => {
    const tracker = { firstSample: null as number | null }
    const r = evaluateFirstPlayingSnapshot(
      { state: 'error', mediaTime: 1, title: 'x', startedAt: 'now' },
      tracker,
    )
    expect(r).toEqual({ kind: 'terminal', state: 'error', title: 'x', startedAt: 'now' })
  })

  it('treats `state: idle` as a terminal short-circuit', () => {
    const tracker = { firstSample: null as number | null }
    const r = evaluateFirstPlayingSnapshot({ state: 'idle' }, tracker)
    expect(r.kind).toBe('terminal')
    if (r.kind === 'terminal') expect(r.state).toBe('idle')
  })
})
