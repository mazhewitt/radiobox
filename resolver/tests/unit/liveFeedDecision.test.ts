import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  decideLiveFeed,
  getVpnReadiness,
  getLiveFeedDecision,
  getLastKnownVpnReadiness,
  clearVpnCache,
  LIVE_TIMEOUT_GRACE_MS,
  LIVE_TIMEOUT_MAX_CONSECUTIVE,
  type VpnReadiness,
} from '../../src/vpn.js'

/**
 * `.scratch/bbc-live-stall-recovery/03` (decision: a timeout is not the same
 * as not-UK) + `.scratch/health-hangs-during-vpn-readiness-timeout/01`
 * (single-flight readiness, `/health` never awaits a stale probe).
 */

const T0 = Date.parse('2026-09-23T16:47:00.000Z')
const GB: VpnReadiness = { connected: true, detected_country: 'GB', last_check: 'x' }
const NOT_UK: VpnReadiness = { connected: false, detected_country: 'US', last_check: 'x' }
const BLACKLISTED_GB: VpnReadiness = { connected: false, detected_country: 'GB', last_check: 'x' }
const TIMEOUT: VpnReadiness = { connected: false, detected_country: null, last_check: 'x', reason: 'check_timeout' }
const FAILED: VpnReadiness = { connected: false, detected_country: null, last_check: 'x', reason: 'check_failed' }

describe('decideLiveFeed', () => {
  it('fresh GB resolves UK, not degraded', () => {
    expect(decideLiveFeed(GB, null, 0, T0)).toEqual({ feed: 'uk', degraded: false, basis: 'probe_gb' })
  })

  it('a positive non-GB answer resolves WW even with a recent good GB', () => {
    expect(decideLiveFeed(NOT_UK, T0 - 1_000, 0, T0)).toEqual({ feed: 'ww', degraded: true, basis: 'not_uk' })
    expect(decideLiveFeed(BLACKLISTED_GB, T0 - 1_000, 0, T0)).toEqual({ feed: 'ww', degraded: true, basis: 'not_uk' })
  })

  // spec: content-resolution/a-transient-probe-timeout-after-a-recent-good-uk-answer-keeps-live-radio-on-the-uk-feed
  it('a timeout with a recent good GB resolves UK on the override basis', () => {
    expect(decideLiveFeed(TIMEOUT, T0 - 60_000, 1, T0)).toEqual({ feed: 'uk', degraded: false, basis: 'timeout_recent_gb' })
    expect(decideLiveFeed(TIMEOUT, T0 - LIVE_TIMEOUT_GRACE_MS, 1, T0).feed).toBe('uk')
  })

  it('a timeout with an old or no good GB resolves WW', () => {
    expect(decideLiveFeed(TIMEOUT, T0 - LIVE_TIMEOUT_GRACE_MS - 1, 1, T0)).toEqual({ feed: 'ww', degraded: true, basis: 'not_uk' })
    expect(decideLiveFeed(TIMEOUT, null, 1, T0)).toEqual({ feed: 'ww', degraded: true, basis: 'not_uk' })
  })

  // spec: content-resolution/a-transient-probe-timeout-after-a-recent-good-uk-answer-keeps-live-radio-on-the-uk-feed
  it('N consecutive timeouts resolve WW', () => {
    expect(decideLiveFeed(TIMEOUT, T0 - 1_000, LIVE_TIMEOUT_MAX_CONSECUTIVE - 1, T0).feed).toBe('uk')
    expect(decideLiveFeed(TIMEOUT, T0 - 1_000, LIVE_TIMEOUT_MAX_CONSECUTIVE, T0)).toEqual({ feed: 'ww', degraded: true, basis: 'not_uk' })
  })

  // spec: content-resolution-service/gluetun-is-not-connected-but-live-radio-still-plays
  it('check_failed does not get the timeout override', () => {
    expect(decideLiveFeed(FAILED, T0 - 1_000, 0, T0)).toEqual({ feed: 'ww', degraded: true, basis: 'not_uk' })
  })

  it('records the decided constants (N=3, 10 min)', () => {
    expect(LIVE_TIMEOUT_MAX_CONSECUTIVE).toBe(3)
    expect(LIVE_TIMEOUT_GRACE_MS).toBe(600_000)
  })
})

// ── probe-driven state ───────────────────────────────────────────────────────

type Reply = { kind: 'gb' } | { kind: 'us' } | { kind: 'timeout' } | { kind: 'hang' }

function abortError() {
  const e = new Error('aborted')
  e.name = 'AbortError'
  return e
}

function stubFetch(replies: Reply[]) {
  const pending: Array<(v: unknown) => void> = []
  const fetchMock = vi.fn(async () => {
    const r = replies.shift() ?? { kind: 'hang' }
    if (r.kind === 'timeout') throw abortError()
    if (r.kind === 'hang') return new Promise(resolve => pending.push(resolve))
    const body = r.kind === 'gb'
      ? { 'X-Country': 'gb', 'X-Ip_is_uk_combined': 'yes' }
      : { 'X-Country': 'us', 'X-Ip_is_uk_combined': 'no' }
    return { ok: true, json: async () => body }
  })
  vi.stubGlobal('fetch', fetchMock)
  const release = (kind: 'gb' | 'us') => {
    const body = kind === 'gb'
      ? { 'X-Country': 'gb', 'X-Ip_is_uk_combined': 'yes' }
      : { 'X-Country': 'us', 'X-Ip_is_uk_combined': 'no' }
    for (const r of pending.splice(0)) r({ ok: true, json: async () => body })
  }
  return { fetchMock, release }
}

describe('readiness tracking behind the live-feed decision', () => {
  beforeEach(() => clearVpnCache())
  afterEach(() => {
    vi.unstubAllGlobals()
    clearVpnCache()
  })

  // spec: content-resolution-service/a-readiness-timeout-shortly-after-a-good-uk-answer-does-not-degrade-live-radio
  // spec: live-radio/a-transient-readiness-timeout-after-a-recent-good-uk-answer-stays-on-the-uk-feed
  it('raw readiness stays honest (connected:false check_timeout) while live radio resolves UK', async () => {
    stubFetch([{ kind: 'gb' }, { kind: 'timeout' }])
    await getVpnReadiness(T0)
    const raw = await getVpnReadiness(T0 + 11_000)
    expect(raw).toMatchObject({ connected: false, reason: 'check_timeout' })
    expect(await getLiveFeedDecision(T0 + 12_000)).toEqual({ feed: 'uk', degraded: false, basis: 'timeout_recent_gb' })
    // /health's view is the same honest raw answer.
    expect(await getLastKnownVpnReadiness(T0 + 12_000)).toMatchObject({ connected: false, reason: 'check_timeout' })
  })

  it('three consecutive timeouts resolve WW; a non-timeout answer resets the count', async () => {
    stubFetch([{ kind: 'gb' }, { kind: 'timeout' }, { kind: 'timeout' }, { kind: 'gb' }, { kind: 'timeout' }, { kind: 'timeout' }, { kind: 'timeout' }])
    await getVpnReadiness(T0)
    await getVpnReadiness(T0 + 11_000)
    await getVpnReadiness(T0 + 22_000)
    expect((await getLiveFeedDecision(T0 + 23_000)).feed).toBe('uk')
    await getVpnReadiness(T0 + 33_000) // gb resets
    await getVpnReadiness(T0 + 44_000)
    await getVpnReadiness(T0 + 55_000)
    expect((await getLiveFeedDecision(T0 + 56_000)).feed).toBe('uk')
    await getVpnReadiness(T0 + 66_000) // third consecutive timeout
    expect(await getLiveFeedDecision(T0 + 67_000)).toEqual({ feed: 'ww', degraded: true, basis: 'not_uk' })
  })

  // spec: content-resolution-service/gluetun-is-not-connected-but-live-radio-still-plays
  // spec: live-radio/uk-rights-regression-is-detected-and-degrades-rather-than-failing
  it('a positive non-GB answer is WW even straight after a good GB', async () => {
    stubFetch([{ kind: 'gb' }, { kind: 'us' }])
    await getVpnReadiness(T0)
    expect(await getLiveFeedDecision(T0 + 11_000)).toEqual({ feed: 'ww', degraded: true, basis: 'not_uk' })
  })

  // spec: content-resolution-service/concurrent-readiness-checks-share-one-probe
  it('single-flight: two concurrent stale callers share one probe', async () => {
    const { fetchMock, release } = stubFetch([{ kind: 'hang' }])
    const a = getVpnReadiness(T0)
    const b = getVpnReadiness(T0 + 1)
    expect(fetchMock).toHaveBeenCalledTimes(1)
    release('gb')
    expect(await a).toMatchObject({ connected: true })
    expect(await b).toMatchObject({ connected: true })
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  // spec: live-radio/a-transient-readiness-timeout-after-a-recent-good-uk-answer-stays-on-the-uk-feed
  it('live radio skips the stale-cache wait when the last answer was a covered timeout, refreshing in the background', async () => {
    const { fetchMock } = stubFetch([{ kind: 'gb' }, { kind: 'timeout' }, { kind: 'hang' }])
    await getVpnReadiness(T0)
    await getVpnReadiness(T0 + 11_000)
    // Cache is stale again; the next probe would hang. The decision must not wait on it.
    const decision = await Promise.race([
      getLiveFeedDecision(T0 + 22_000),
      new Promise(resolve => setTimeout(() => resolve('blocked'), 200)),
    ])
    expect(decision).toEqual({ feed: 'uk', degraded: false, basis: 'timeout_recent_gb' })
    expect(fetchMock).toHaveBeenCalledTimes(3)
  })

  it('live radio still awaits the probe when the stale cached answer was a good GB (normal path unchanged)', async () => {
    const { fetchMock } = stubFetch([{ kind: 'gb' }, { kind: 'hang' }])
    await getVpnReadiness(T0)
    const decision = await Promise.race([
      getLiveFeedDecision(T0 + 11_000),
      new Promise(resolve => setTimeout(() => resolve('blocked'), 200)),
    ])
    expect(decision).toBe('blocked')
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })
})

describe('getLastKnownVpnReadiness (/health)', () => {
  beforeEach(() => clearVpnCache())
  afterEach(() => {
    vi.unstubAllGlobals()
    clearVpnCache()
  })

  it('first call with no cached value awaits the check', async () => {
    const { release } = stubFetch([{ kind: 'hang' }])
    let settled = false
    const p = getLastKnownVpnReadiness(T0).then(v => { settled = true; return v })
    await new Promise(r => setTimeout(r, 50))
    expect(settled).toBe(false)
    release('gb')
    expect(await p).toMatchObject({ connected: true, detected_country: 'GB' })
  })

  // spec: content-resolution-service/a-slow-readiness-probe-does-not-stall-health
  it('a stale cache returns the last known answer immediately and the refresh lands later', async () => {
    const { fetchMock, release } = stubFetch([{ kind: 'gb' }, { kind: 'hang' }])
    await getLastKnownVpnReadiness(T0)
    const stale = await Promise.race([
      getLastKnownVpnReadiness(T0 + 11_000),
      new Promise(resolve => setTimeout(() => resolve('blocked'), 200)),
    ])
    expect(stale).toMatchObject({ connected: true, detected_country: 'GB' })
    expect(fetchMock).toHaveBeenCalledTimes(2)
    release('us')
    await new Promise(r => setTimeout(r, 0))
    expect(await getLastKnownVpnReadiness(T0 + 12_000)).toMatchObject({ connected: false, detected_country: 'US' })
  })
})
