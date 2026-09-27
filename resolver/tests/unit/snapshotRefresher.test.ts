import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import {
  SnapshotRefresher,
  flatRetryPolicy,
  backoffRetryPolicy,
  defaultSnapshotPath,
  isNonEmptyString,
  REFRESH_INTERVAL_MS,
  REFRESH_MAX_AGE_MS,
  type RetryPolicy,
} from '../../src/catalog/snapshotRefresher.js'

type Src = 'network' | 'snapshot' | 'empty'

/** Minimal configuration: `outcomes` scripts each refresh as ok / soft-fail / throw. */
class FakeRefresher extends SnapshotRefresher<number, Src> {
  calls = 0
  outcomes: Array<'ok' | 'fail' | 'throw'> = []
  constructor(policy: RetryPolicy, readonly logger = { warn: vi.fn(), info: vi.fn() }) {
    super(logger, 'empty', policy, 'fake tick error')
  }
  async warm(): Promise<void> {
    this.replace(new Map([['a', 1]]))
    this.source = 'snapshot'
  }
  protected async refresh(): Promise<void> {
    this.calls++
    const o = this.outcomes.shift() ?? 'ok'
    if (o === 'throw') {
      this.failures++
      throw new Error('boom')
    }
    if (o === 'fail') {
      this.failures++
      return
    }
    this.replace(new Map([['b', 2], ['c', 3]]))
    this.source = 'network'
    this.lastFetchAt = Date.now()
    this.failures = 0
  }
}

beforeEach(() => {
  vi.useFakeTimers()
  vi.setSystemTime(new Date('2026-01-01T00:00:00Z'))
})
afterEach(() => {
  vi.clearAllTimers()
  vi.useRealTimers()
})

describe('shared constants and helpers', () => {
  it('interval is 1 h and max-age is 24 h', () => {
    expect(REFRESH_INTERVAL_MS).toBe(60 * 60 * 1_000)
    expect(REFRESH_MAX_AGE_MS).toBe(24 * 60 * 60 * 1_000)
  })
  it.each([
    ['x', true],
    ['  ', false],
    ['', false],
    [3, false],
    [undefined, false],
  ])('isNonEmptyString(%j) = %s', (v, want) => {
    expect(isNonEmptyString(v)).toBe(want)
  })
  it('defaultSnapshotPath prefers the env var, else cwd/fileName', () => {
    delete process.env.RB_TEST_SNAP
    expect(defaultSnapshotPath('RB_TEST_SNAP', 'f.json')).toBe(`${process.cwd()}/f.json`)
    process.env.RB_TEST_SNAP = '/x/y.json'
    expect(defaultSnapshotPath('RB_TEST_SNAP', 'f.json')).toBe('/x/y.json')
    delete process.env.RB_TEST_SNAP
  })
})

describe('retry policies', () => {
  it.each([
    ['network', 0, REFRESH_INTERVAL_MS],
    ['network', 3, REFRESH_INTERVAL_MS],
    ['snapshot', 0, 60_000],
    ['empty', 5, 60_000],
  ])('flat(60s): source=%s failures=%d -> %d', (source, failures, want) => {
    expect(flatRetryPolicy(60_000).delayMs({ source, failures })).toBe(want)
  })
  const M = 60_000
  it.each([
    ['network', 0, REFRESH_INTERVAL_MS],
    ['network', 1, 10 * M],
    ['snapshot', 0, 5 * M],
    ['empty', 1, 10 * M],
    ['empty', 2, 20 * M],
    ['empty', 3, 40 * M],
    ['empty', 4, REFRESH_INTERVAL_MS],
    ['empty', 9, REFRESH_INTERVAL_MS],
  ])('backoff(5m): source=%s failures=%d -> %d', (source, failures, want) => {
    expect(backoffRetryPolicy(5 * M).delayMs({ source, failures })).toBe(want)
  })
})

describe('SnapshotRefresher', () => {
  it('replace() swaps contents in place; getSource reflects state', async () => {
    const r = new FakeRefresher(flatRetryPolicy(60_000))
    const ref = r.entries()
    expect(r.getSource()).toBe('empty')
    await r.warm()
    expect(r.getSource()).toBe('snapshot')
    expect([...ref.keys()]).toEqual(['a'])
    await (r as any).tick()
    expect(r.entries()).toBe(ref)
    expect([...ref.keys()]).toEqual(['b', 'c'])
    expect(r.getSource()).toBe('network')
  })

  it('tick is a no-op while the held copy is younger than max-age', async () => {
    const r = new FakeRefresher(flatRetryPolicy(60_000))
    await (r as any).tick()
    expect(r.calls).toBe(1)
    vi.setSystemTime(Date.now() + REFRESH_MAX_AGE_MS - 1)
    await (r as any).tick()
    expect(r.calls).toBe(1)
    vi.setSystemTime(Date.now() + 1)
    await (r as any).tick()
    expect(r.calls).toBe(2)
  })

  it('flat policy: degraded retries every 60 s, then hourly once healthy', async () => {
    const r = new FakeRefresher(flatRetryPolicy(60_000))
    r.outcomes = ['fail', 'ok']
    r.start()
    await vi.advanceTimersByTimeAsync(59_999)
    expect(r.calls).toBe(0)
    await vi.advanceTimersByTimeAsync(1)
    expect(r.calls).toBe(1)
    await vi.advanceTimersByTimeAsync(60_000)
    expect(r.calls).toBe(2)
    expect(r.getSource()).toBe('network')
    // Now on the hourly ticker; ticks are no-ops until 24 h have passed.
    await vi.advanceTimersByTimeAsync(REFRESH_MAX_AGE_MS - 1)
    expect(r.calls).toBe(2)
    await vi.advanceTimersByTimeAsync(REFRESH_INTERVAL_MS)
    expect(r.calls).toBe(3)
  })

  it('backoff policy: 5m, 10m, 20m after consecutive failures; a thrown tick is logged and rearms', async () => {
    const M = 60_000
    const r = new FakeRefresher(backoffRetryPolicy(5 * M))
    r.outcomes = ['fail', 'throw', 'ok']
    r.start()
    await vi.advanceTimersByTimeAsync(5 * M)
    expect(r.calls).toBe(1)
    await vi.advanceTimersByTimeAsync(10 * M - 1)
    expect(r.calls).toBe(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(r.calls).toBe(2)
    expect(r.logger.warn).toHaveBeenCalledWith('fake tick error: boom')
    await vi.advanceTimersByTimeAsync(20 * M - 1)
    expect(r.calls).toBe(2)
    await vi.advanceTimersByTimeAsync(1)
    expect(r.calls).toBe(3)
    expect(r.getSource()).toBe('network')
  })
})
