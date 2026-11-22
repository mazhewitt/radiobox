import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import {
  startVpnReadinessLog,
  readinessLogIntervalMs,
  clearVpnCache,
  type VpnReadiness,
} from '../../src/vpn.js'

/**
 * `.scratch/bbc-vpn-uk-exit-blocked/02-vpn-block-invisible.md`
 *
 * When BBC blacklisted the VPN exit IP the box stayed green for 7.5 hours:
 * `/health` had `{"connected":false,"detected_country":"GB"}` the whole time
 * but readiness is only computed ON DEMAND, so Loki held no steady-state
 * signal for an alert to key off. This is the periodic emitter that supplies
 * one.
 */

function makeLog() {
  const lines: Array<Record<string, unknown>> = []
  return {
    lines,
    // Snapshot the object the way pino's serialiser would: an emitter that
    // mutated a shared object between ticks must not read as two distinct
    // lines here.
    info(obj: object) {
      lines.push(JSON.parse(JSON.stringify(obj)))
    },
  }
}

const UK: VpnReadiness = { connected: true, detected_country: 'GB', last_check: '2026-08-06T00:00:00.000Z' }
const BLACKLISTED: VpnReadiness = { connected: false, detected_country: 'GB', last_check: '2026-08-06T00:01:00.000Z' }
const TUNNEL_DOWN: VpnReadiness = {
  connected: false,
  detected_country: null,
  last_check: '2026-08-06T00:02:00.000Z',
  reason: 'check_failed',
}

describe('periodic VPN readiness log line', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    clearVpnCache()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  // spec: log-aggregation/two-intervals-elapse
  it('emits one structured line per interval', async () => {
    const log = makeLog()
    const handle = startVpnReadinessLog(log, { intervalMs: 60_000, getReadiness: async () => UK })
    expect(log.lines).toHaveLength(0)

    await vi.advanceTimersByTimeAsync(60_000)
    expect(log.lines).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(60_000)
    expect(log.lines).toHaveLength(2)

    expect(log.lines[0]).toMatchObject({
      msg: 'vpn readiness',
      connected: true,
      detected_country: 'GB',
    })

    handle?.stop()
    await vi.advanceTimersByTimeAsync(180_000)
    expect(log.lines).toHaveLength(2)
  })

  // spec: log-aggregation/the-two-failure-modes-are-distinguishable
  it('distinguishes a blacklisted UK exit from a dead tunnel', async () => {
    const log = makeLog()
    const readings = [BLACKLISTED, TUNNEL_DOWN]
    const handle = startVpnReadinessLog(log, {
      intervalMs: 60_000,
      getReadiness: async () => readings.shift() ?? TUNNEL_DOWN,
    })

    await vi.advanceTimersByTimeAsync(120_000)
    handle?.stop()

    expect(log.lines[0]).toMatchObject({
      msg: 'vpn readiness',
      connected: false,
      detected_country: 'GB',
    })
    expect(log.lines[1]).toMatchObject({
      msg: 'vpn readiness',
      connected: false,
      detected_country: null,
      reason: 'check_failed',
    })
    expect(log.lines[0]).not.toEqual(log.lines[1])
  })

  // spec: log-aggregation/the-emitter-is-disabled
  it('starts no timer when the interval is 0', async () => {
    const log = makeLog()
    const handle = startVpnReadinessLog(log, { intervalMs: 0, getReadiness: async () => UK })

    expect(handle).toBeNull()
    await vi.advanceTimersByTimeAsync(600_000)
    expect(log.lines).toHaveLength(0)
  })

  it('never lets a failing readiness check kill the timer', async () => {
    const log = makeLog()
    let calls = 0
    const handle = startVpnReadinessLog(log, {
      intervalMs: 60_000,
      getReadiness: async () => {
        calls += 1
        if (calls === 1) throw new Error('boom')
        return TUNNEL_DOWN
      },
    })

    await vi.advanceTimersByTimeAsync(120_000)
    handle?.stop()

    expect(calls).toBe(2)
    expect(log.lines).toHaveLength(1)
    expect(log.lines[0]).toMatchObject({ msg: 'vpn readiness', connected: false })
  })

  it('reads the interval from the environment, defaulting to 60 s', () => {
    expect(readinessLogIntervalMs({})).toBe(60_000)
    expect(readinessLogIntervalMs({ RADIOBOX_VPN_READINESS_LOG_INTERVAL_MS: '30000' })).toBe(30_000)
    expect(readinessLogIntervalMs({ RADIOBOX_VPN_READINESS_LOG_INTERVAL_MS: '0' })).toBe(0)
    // Garbage must not silently disable the only proactive geo-block detector.
    expect(readinessLogIntervalMs({ RADIOBOX_VPN_READINESS_LOG_INTERVAL_MS: 'soon' })).toBe(60_000)
  })
})
