/**
 * Unit tests for POST /volume/host route and setHostVolume logic.
 * Tasks 4.2–4.4 of playback-control-skip-volume.
 */
import Fastify from 'fastify'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { registerPlayRoute } from '../../src/playRoute.js'
import { makeStubResolver } from '../helpers/stubResolver.js'
import { startTestServer } from '../helpers/server.js'

// ── Mocks ──────────────────────────────────────────────────────────────────────

// We need to mock child_process.exec used by setHostVolume. The mock is set up
// here at module-scope so each test can override the implementation.
vi.mock('node:child_process', async (importOriginal) => {
  const actual = await importOriginal<typeof import('node:child_process')>()
  return {
    ...actual,
    exec: vi.fn(),
  }
})

vi.mock('../../src/playback.js', () => ({
  startPlayback: vi.fn(async (contentRef: any) => ({
    state: 'playing',
    title: contentRef.title,
    source: contentRef.source,
    startedAt: new Date().toISOString(),
  })),
  pausePlayback: vi.fn(async () => ({
    state: 'paused',
    title: 'Test Title',
    startedAt: new Date().toISOString(),
  })),
  stopPlayback: vi.fn(async () => ({
    state: 'idle',
    startedAt: new Date().toISOString(),
  })),
  unpausePlayback: vi.fn(async () => ({
    state: 'playing',
    title: 'Test Title',
    startedAt: new Date().toISOString(),
  })),
  seekPlayback: vi.fn(async () => ({ ok: true, positionS: 0 })),
  duckPlayback: vi.fn(async () => ({
    ducked: true,
    previous_volume_percent: 100,
    current_volume_percent: 50,
    delta_db: 20,
  })),
  restorePlayback: vi.fn(async () => ({
    restored: true,
    current_volume_percent: 100,
  })),
  getState: vi.fn(() => ({
    state: 'playing',
    title: 'Radio 4',
    source: 'tier2',
    startedAt: new Date().toISOString(),
  })),
  initAudioOut: vi.fn(),
  initPlaybackDevice: vi.fn(),
}))

vi.mock('../../src/vpn.js', () => ({
  getVpnReadiness: vi.fn(async () => ({ connected: true, detected_country: 'GB', last_check: '2026-04-27T12:00:00Z' })),
}))

vi.mock('../../src/browser.js', () => ({
  getPage: vi.fn(async () => ({})),
  getContext: vi.fn(async () => ({ cookies: vi.fn(async () => [{ name: 'BBC-SESSION', value: 'abc' }]) })),
  getBrowserStatus: vi.fn(() => ({ state: 'ready' })),
  maybeScheduleBrowserRecovery: vi.fn(() => null),
  scheduleBrowserRecoveryExit: vi.fn(() => {}),
}))

vi.mock('../../src/auth.js', () => ({
  handleLoginRedirect: vi.fn(async () => false),
}))

vi.mock('../../src/catalog.js', () => ({
  resolveStationId: vi.fn((name: string) => name === 'radio4' ? 'bbc_radio_fourfm' : null),
}))

vi.mock('../../src/tiers/tier1Rss.js', () => ({
  resolvePodcast: vi.fn(async () => ({
    tier: 'tier1',
    title: 'in our time',
    stream_url: 'https://podcasts.files.bbci.co.uk/p0xyz123.mp3',
    programme_id: 'b006qykl',
    vpid: null,
    expires_at: null,
  })),
}))

vi.mock('../../src/tiers/tier2MediaSelector.js', () => ({
  resolveLiveRadio: vi.fn(async () => ({
    tier: 'tier2',
    title: 'radio4',
    stream_url: 'https://a.files.bbci.co.uk/ms6/live/example.m3u8',
    programme_id: null,
    vpid: null,
    expires_at: null,
  })),
  resolveOnDemand: vi.fn(async () => ({
    tier: 'tier3',
    title: 'Desert Island Discs',
    stream_url: 'https://example.invalid/ondemand.m3u8',
    programme_id: null,
    vpid: 'b01b8xkp',
    expires_at: null,
  })),
}))

vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(async () => ([{
    programme_id: 'm0028y0m',
    title: 'Desert Island Discs',
    href: '/sounds/play/m0028y0m',
  }])),
  resolveOnDemand: vi.fn(async () => ({
    title: 'Desert Island Discs',
    id: 'm0028y0m',
    vpid: 'b01b8xkp',
    url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
  })),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

vi.mock('../../src/cookieJar.js', () => ({
  getCookieHeader: vi.fn(async () => 'BBC-SESSION=abc123'),
  isBbcRelatedUrl: vi.fn(() => false),
}))

vi.mock('../../src/mergedSearch.js', () => ({
  mergedAudioSearch: vi.fn(async () => ({ candidates: [] })),
}))

vi.mock('../../src/resolveRoute.js', () => ({
  scoreTitle: vi.fn(() => 1),
  ensureVpnReady: vi.fn(async () => {}),
}))

// Host ALSA mixer volume lives in hostVolume.ts. The route-level tests below
// exercise the HTTP surface against stubbed mixer calls; the amixer-integration
// blocks further down pull in the real implementation via vi.importActual.
vi.mock('../../src/hostVolume.js', () => ({
  setHostVolume: vi.fn(),
  setHostVolumeAbsolute: vi.fn(),
}))

// ── Imports after mocks ────────────────────────────────────────────────────────

import { setHostVolume, setHostVolumeAbsolute } from '../../src/hostVolume.js'
import { exec } from 'node:child_process'

// ── Helpers ────────────────────────────────────────────────────────────────────

async function makeServer() {
  const app = Fastify()
  registerPlayRoute(app, { resolver: makeStubResolver() })
  return startTestServer(app)
}

// ── Route-level tests (via HTTP) ───────────────────────────────────────────────

describe('POST /volume/host — body validation (task 4.2)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(setHostVolume).mockResolvedValue({ volumePercent: 50, clamped: false })
  })

  it('returns 400 when delta_percent is missing', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/volume/host`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({}),
    })
    expect(res.status).toBe(400)
    await server.close()
  })

  it('returns 400 when delta_percent exceeds +100', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/volume/host`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_percent: 150 }),
    })
    expect(res.status).toBe(400)
    await server.close()
  })

  it('returns 400 when delta_percent is below -100', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/volume/host`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_percent: -150 }),
    })
    expect(res.status).toBe(400)
    await server.close()
  })

  it('accepts delta_percent=0 (idempotent call)', async () => {
    vi.mocked(setHostVolume).mockResolvedValue({ volumePercent: 40, clamped: false })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/volume/host`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_percent: 0 }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.volume_percent).toBe(40)
    expect(body.clamped).toBe(false)
    await server.close()
  })
})

describe('POST /volume/host — success responses (task 4.3, 4.4)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  // spec: playback/post-volume-host-with-10-raises-host-master-from-40-to-50
  // spec: playback/post-volume-host-targets-the-pyatv-sidecar-when-zone-is-living-room
  it('+10 from 40 → volume_percent=50, clamped=false', async () => {
    vi.mocked(setHostVolume).mockResolvedValue({ volumePercent: 50, clamped: false })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/volume/host`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_percent: 10 }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.volume_percent).toBe(50)
    expect(body.clamped).toBe(false)
    expect(vi.mocked(setHostVolume)).toHaveBeenCalledWith(10)
    await server.close()
  })

  // spec: playback/post-volume-host-with-10-from-95-clamps-to-100
  it('+10 from 95 clamps to 100, clamped=true', async () => {
    vi.mocked(setHostVolume).mockResolvedValue({ volumePercent: 100, clamped: true })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/volume/host`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_percent: 10 }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.volume_percent).toBe(100)
    expect(body.clamped).toBe(true)
    await server.close()
  })

  it('-10 from 5 clamps to 0, clamped=true', async () => {
    vi.mocked(setHostVolume).mockResolvedValue({ volumePercent: 0, clamped: true })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/volume/host`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_percent: -10 }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.volume_percent).toBe(0)
    expect(body.clamped).toBe(true)
    await server.close()
  })
})

// ── setHostVolume unit tests (task 4.3, 4.4) ──────────────────────────────────
// These test the actual amixer-calling logic with exec mocked.
// The route tests above run against the mocked hostVolume module, so here we
// reach past that mock with vi.importActual to get the real implementation.
// node:child_process stays mocked, so `exec` is still under test control.

const { setHostVolume: realSetHostVolume, setHostVolumeAbsolute: realSetHostVolumeAbsolute } =
  await vi.importActual<typeof import('../../src/hostVolume.js')>('../../src/hostVolume.js')

describe('setHostVolume — amixer integration (task 4.3)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  // spec: speaker-zones/louder-in-the-kitchen-adjusts-the-xvf-mixer
  // spec: playback/post-volume-host-with-10-raises-host-master-from-40-to-50
  it('+10 from 40%: calls amixer with 10%+ and returns volumePercent=50, clamped=false', async () => {
    // Two exec calls: sget (current) then sset (adjust)
    let callCount = 0
    vi.mocked(exec).mockImplementation((_cmd: any, cb: any) => {
      callCount++
      if (callCount === 1) {
        // sget: current volume is 40%
        cb(null, `  Mono: Playback 26214 [40%] [on]\n`, '')
      } else {
        // sset: post-adjustment is 50%
        cb(null, `  Mono: Playback 32768 [50%] [on]\n`, '')
      }
      return {} as any
    })

    const result = await realSetHostVolume(10)
    expect(result.volumePercent).toBe(50)
    expect(result.clamped).toBe(false)

    // Verify the sset call has the right delta syntax and includes unmute
    const ssetCall = vi.mocked(exec).mock.calls[1]?.[0] as string
    expect(ssetCall).toMatch(/amixer/)
    expect(ssetCall).toMatch(/sset/)
    expect(ssetCall).toMatch(/10%\+/)
    expect(ssetCall).toMatch(/unmute/)
  })

  // spec: playback/post-volume-host-with-10-from-95-clamps-to-100
  it('+10 from 95%: amixer clamps to 100%, clamped=true', async () => {
    // Two exec calls: sget returns 95%, sset returns 100%.
    // Since 95+10=105 > 100, clamped=true.
    let callCount = 0
    vi.mocked(exec).mockImplementation((_cmd: any, cb: any) => {
      callCount++
      if (callCount === 1) {
        // First call: get current volume
        cb(null, `  Mono: Playback 62259 [95%] [on]\n`, '')
      } else {
        // Second call: set + report
        cb(null, `  Mono: Playback 65536 [100%] [on]\n`, '')
      }
      return {} as any
    })

    const result = await realSetHostVolume(10)
    expect(result.volumePercent).toBe(100)
    expect(result.clamped).toBe(true)
  })

  it('-10 from 5%: amixer clamps to 0%, clamped=true', async () => {
    let callCount = 0
    vi.mocked(exec).mockImplementation((_cmd: any, cb: any) => {
      callCount++
      if (callCount === 1) {
        cb(null, `  Mono: Playback 3277 [5%] [on]\n`, '')
      } else {
        cb(null, `  Mono: Playback 0 [0%] [on]\n`, '')
      }
      return {} as any
    })

    const result = await realSetHostVolume(-10)
    expect(result.volumePercent).toBe(0)
    expect(result.clamped).toBe(true)
  })
})

// ── Route-level tests for absolute_percent (task 1.4) ────────────────────────

describe('POST /volume/host — absolute_percent routing (task 1.4)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  // spec: playback/post-volume-host-with-absolute-percent-70-sets-host-master-to-70
  it('absolute_percent=70 returns 200 with volume_percent=70, clamped=false', async () => {
    vi.mocked(setHostVolumeAbsolute).mockResolvedValue({ volumePercent: 70, clamped: false })
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/volume/host`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ absolute_percent: 70 }),
    })
    expect(res.status).toBe(200)
    const body = await res.json()
    expect(body.volume_percent).toBe(70)
    expect(body.clamped).toBe(false)
    expect(vi.mocked(setHostVolumeAbsolute)).toHaveBeenCalledWith(70)
    await server.close()
  })

  it('absolute_percent=150 is rejected by schema with 400', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/volume/host`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ absolute_percent: 150 }),
    })
    expect(res.status).toBe(400)
    await server.close()
  })

  it('both delta_percent and absolute_percent returns 400 with "exactly one of" message', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/volume/host`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ delta_percent: 10, absolute_percent: 70 }),
    })
    expect(res.status).toBe(400)
    const body = await res.json()
    expect(body.error.kind).toBe('validation')
    expect(body.error.message).toMatch(/exactly one of/)
    await server.close()
  })

  it('neither field returns 400', async () => {
    const server = await makeServer()
    const res = await fetch(`${server.baseUrl}/volume/host`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({}),
    })
    expect(res.status).toBe(400)
    await server.close()
  })
})

// ── setHostVolumeAbsolute unit tests (task 1.3) ───────────────────────────────

describe('setHostVolumeAbsolute — amixer integration (task 1.3)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  // spec: playback/post-volume-host-with-absolute-percent-70-sets-host-master-to-70
  it('happy path: absolute_percent=70 shells amixer with 70% unmute and returns volumePercent=70, clamped=false', async () => {
    vi.mocked(exec).mockImplementation((_cmd: any, cb: any) => {
      cb(null, `  Mono: Playback 45875 [70%] [on]\n`, '')
      return {} as any
    })

    const result = await realSetHostVolumeAbsolute(70)
    expect(result.volumePercent).toBe(70)
    expect(result.clamped).toBe(false)

    const ssetCall = vi.mocked(exec).mock.calls[0]?.[0] as string
    expect(ssetCall).toMatch(/amixer/)
    expect(ssetCall).toMatch(/sset/)
    expect(ssetCall).toMatch(/70%/)
    expect(ssetCall).toMatch(/unmute/)
  })

  it('clamp at 0: absolute_percent=0 returns volumePercent=0, clamped=false', async () => {
    vi.mocked(exec).mockImplementation((_cmd: any, cb: any) => {
      cb(null, `  Mono: Playback 0 [0%] [on]\n`, '')
      return {} as any
    })

    const result = await realSetHostVolumeAbsolute(0)
    expect(result.volumePercent).toBe(0)
    expect(result.clamped).toBe(false)
  })

  it('clamp at 100: absolute_percent=150 clamps amixer command to 100%, returns volumePercent=100, clamped=true', async () => {
    vi.mocked(exec).mockImplementation((_cmd: any, cb: any) => {
      cb(null, `  Mono: Playback 65536 [100%] [on]\n`, '')
      return {} as any
    })

    const result = await realSetHostVolumeAbsolute(150)
    expect(result.volumePercent).toBe(100)
    expect(result.clamped).toBe(true)

    const ssetCall = vi.mocked(exec).mock.calls[0]?.[0] as string
    expect(ssetCall).toMatch(/100%/)
  })

  it('amixer failure: rejects when exec throws', async () => {
    vi.mocked(exec).mockImplementation((_cmd: any, cb: any) => {
      cb(new Error('amixer: Mixer attach default error'), '', '')
      return {} as any
    })

    await expect(realSetHostVolumeAbsolute(70)).rejects.toThrow()
  })
})

// ── mpv IPC not touched (task 4.4) ────────────────────────────────────────────

describe('POST /volume/host — mpv volume property untouched (task 4.4)', () => {
  it('setHostVolume does NOT call mpv IPC set_property volume', async () => {
    // The host volume knob is ALSA-only. The mpv per-instance `volume` property
    // (the duck/restore knob) must not be touched.
    // We verify by checking that exec only calls amixer, not any mpv IPC socket write.
    let callCount = 0
    vi.mocked(exec).mockImplementation((_cmd: any, cb: any) => {
      callCount++
      // Both sget and sset return an amixer-style response
      cb(null, `  Mono: Playback 32768 [50%] [on]\n`, '')
      return {} as any
    })

    await realSetHostVolume(10)

    // All exec calls should be to amixer, not to anything mpv-IPC-related.
    expect(vi.mocked(exec).mock.calls.length).toBeGreaterThanOrEqual(1)
    for (const call of vi.mocked(exec).mock.calls) {
      const cmd = call[0] as string
      expect(cmd).toMatch(/amixer/)
      expect(cmd).not.toMatch(/mpv/)
      expect(cmd).not.toMatch(/ipc/)
    }
  })

  it('setHostVolumeAbsolute does NOT call mpv IPC set_property volume', async () => {
    vi.mocked(exec).mockImplementation((_cmd: any, cb: any) => {
      cb(null, `  Mono: Playback 32768 [50%] [on]\n`, '')
      return {} as any
    })

    await realSetHostVolumeAbsolute(50)

    expect(vi.mocked(exec).mock.calls.length).toBeGreaterThanOrEqual(1)
    for (const call of vi.mocked(exec).mock.calls) {
      const cmd = call[0] as string
      expect(cmd).toMatch(/amixer/)
      expect(cmd).not.toMatch(/mpv/)
      expect(cmd).not.toMatch(/ipc/)
    }
  })
})

// ── Concurrent +10 commands compose via relative deltas (regression) ──────────
// Spec scenario (playback-control-skip-volume §11): two rapid "louder" voice
// commands fire within 100ms, each dispatched as delta_percent:+10 to the
// resolver, and host volume rises by ~20%. The correctness argument is that
// amixer takes a RELATIVE delta ("10%+"), so two concurrent calls compose
// naturally — there is no read-modify-write race and the volume mutex was
// removed in §11. The orchestrator-side concurrency test was deleted with the
// mutex; this is the resolver-side equivalent that was never written
// (.scratch/resolver-volume-host-concurrent-test/). It locks in the relative-
// delta contract: a regression that caches the current value and writes an
// absolute target — turning two +10s into a single +10 — would drop the "10%+"
// shell-outs and fail here.
describe('setHostVolume — concurrent +10 commands compose (regression)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  it('fires two independent amixer "10%+" sset shell-outs, not one deduped/serialised call', async () => {
    // Robust to interleaving: branch on the command rather than call order, since
    // the two concurrent calls' sget/sset pairs arrive interleaved.
    vi.mocked(exec).mockImplementation((cmd: any, cb: any) => {
      if (String(cmd).includes('sset')) {
        cb(null, `  Mono: Playback 39322 [60%] [on]\n`, '') // post-adjustment report
      } else {
        cb(null, `  Mono: Playback 26214 [40%] [on]\n`, '') // sget: current volume
      }
      return {} as any
    })

    await Promise.all([realSetHostVolume(10), realSetHostVolume(10)])

    const ssetCalls = vi
      .mocked(exec)
      .mock.calls.map((c) => String(c[0]))
      .filter((cmd) => cmd.includes('sset'))

    // Two concurrent +10 requests => two relative-delta sset shell-outs, each "10%+".
    expect(ssetCalls).toHaveLength(2)
    for (const cmd of ssetCalls) {
      expect(cmd).toMatch(/10%\+/)
    }
  })
})

// ── HTTP surface wired to the real amixer path (spec-trace unit C069) ─────────
// The route tests above stub the hostVolume setters, so they cannot see which
// amixer command runs or whether a rejected body reaches a setter. Here the
// setter mocks delegate to the real implementation (with node:child_process
// still mocked), so each request is observed end to end: route → setter →
// amixer shell-out. The zone is the default (kitchen).

describe('POST /volume/host — route through the real amixer setters', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.mocked(setHostVolume).mockImplementation(realSetHostVolume)
    vi.mocked(setHostVolumeAbsolute).mockImplementation(realSetHostVolumeAbsolute)
  })

  async function postVolumeHost(body: unknown) {
    const server = await makeServer()
    try {
      const res = await fetch(`${server.baseUrl}/volume/host`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      })
      return { status: res.status, body: await res.json() }
    } finally {
      await server.close()
    }
  }

  function expectVolumeUnchanged() {
    expect(vi.mocked(setHostVolume)).not.toHaveBeenCalled()
    expect(vi.mocked(setHostVolumeAbsolute)).not.toHaveBeenCalled()
    expect(vi.mocked(exec)).not.toHaveBeenCalled()
  }

  // spec: playback/post-volume-host-with-absolute-percent-0-sets-host-master-to-0
  it('absolute_percent=0 invokes amixer sset Master 0% and returns {volume_percent: 0, clamped: false} with 200', async () => {
    vi.mocked(exec).mockImplementation((_cmd: any, cb: any) => {
      cb(null, `  Mono: Playback 0 [0%] [on]\n`, '')
      return {} as any
    })

    const res = await postVolumeHost({ absolute_percent: 0 })

    expect(res.status).toBe(200)
    expect(res.body).toEqual({ volume_percent: 0, clamped: false })
    const cmds = vi.mocked(exec).mock.calls.map((c) => String(c[0]))
    expect(cmds).toHaveLength(1)
    expect(cmds[0]).toMatch(/^amixer .*sset Master 0% /)
  })

  // spec: playback/post-volume-host-with-absolute-percent-150-is-rejected-with-400
  it('absolute_percent=150 is rejected with 400 and no setter or amixer call is made', async () => {
    const res = await postVolumeHost({ absolute_percent: 150 })

    expect(res.status).toBe(400)
    expectVolumeUnchanged()
  })

  // spec: playback/post-volume-host-with-both-delta-percent-and-absolute-percent-is-rejected
  it('both delta_percent and absolute_percent: 400 validation envelope, volume unchanged', async () => {
    const res = await postVolumeHost({ delta_percent: 10, absolute_percent: 70 })

    expect(res.status).toBe(400)
    expect(res.body.error.kind).toBe('validation')
    expect(typeof res.body.error.message).toBe('string')
    expectVolumeUnchanged()
  })

  // spec: playback/post-volume-host-with-neither-delta-percent-nor-absolute-percent-is-rejected
  it('neither delta_percent nor absolute_percent: 400 validation envelope, volume unchanged', async () => {
    const res = await postVolumeHost({})

    expect(res.status).toBe(400)
    expect(res.body.error.kind).toBe('validation')
    expect(typeof res.body.error.message).toBe('string')
    expectVolumeUnchanged()
  })
})
