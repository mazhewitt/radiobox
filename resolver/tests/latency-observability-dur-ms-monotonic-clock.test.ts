/**
 * latency-observability: the resolver's span dur_ms comes from performance.now.
 *
 * Inside the timed block the wall clock jumps an hour backwards while the
 * monotonic clock advances 2.5 s: dur_ms must follow the monotonic clock.
 */
import { afterEach, describe, expect, it, vi } from 'vitest'
import { runWithTurnId, withSpan } from '../src/span.js'

afterEach(() => {
  vi.restoreAllMocks()
})

describe('latency-observability dur_ms clock', () => {
  // spec: latency-observability/dur-ms-uses-monotonic-clock
  it('derives dur_ms from performance.now, not wall-clock subtraction', async () => {
    let wallMs = 1_800_000_000_000
    let monoMs = 1_000
    vi.spyOn(Date, 'now').mockImplementation(() => wallMs)
    vi.spyOn(performance, 'now').mockImplementation(() => monoMs)

    const lines: Array<Record<string, unknown>> = []
    const log = { info: (obj: Record<string, unknown>) => lines.push(obj) }
    let done: Promise<void> = Promise.resolve()
    runWithTurnId('turn-1', 'inherited', log, () => {
      done = withSpan('resolver.tier1', {}, async () => {
        monoMs += 2_500
        wallMs -= 3_600_000
      }).then(() => undefined)
    })
    await done

    expect(lines).toHaveLength(1)
    expect(lines[0].dur_ms).toBe(2_500)
  })
})
