/**
 * content-resolution: mpv plays the signed URL without cookies or headers.
 *
 * Drives POST /play end to end (real route, real Player, fake mpv on a unix
 * socket) with a resolver that hands back a signed BBC media-services
 * `connection.href` — a bbci.co.uk host, so the default BBC-host cookie attach
 * WOULD fire if the route did not opt out. The cookie jar is mocked to hold a
 * session cookie, so any leak would show up in the mpv argv or spawn env.
 */
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const spawnOptionsSeen: unknown[] = []

vi.mock('node:child_process', (orig) => import('../support/fakeMpv.js').then(async (m) => {
  const mocked = await m.mockChildProcess(orig)
  const spawn = mocked.spawn as (command: string, args?: readonly string[], options?: unknown) => unknown
  return {
    ...mocked,
    spawn: (command: string, args?: readonly string[], options?: unknown) => {
      if (command === 'mpv') spawnOptionsSeen.push(options)
      return spawn(command, args, options)
    },
  }
}))
vi.mock('node:timers/promises', (orig) => import('../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))

const SESSION_COOKIE = 'ckns_atkn=SECRET-SESSION-TOKEN; ckns_id=SECRET-ID'

vi.mock('../../src/cookieJar.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../src/cookieJar.js')>()
  return { ...actual, getCookieHeader: vi.fn(async () => SESSION_COOKIE) }
})

import Fastify, { type FastifyInstance } from 'fastify'
import { fakeMpv, useFakeClock, advance, drive, flushIo } from '../support/fakeMpv.js'
import {
  initAudioOut,
  initPlaybackDevice,
  initMpvIpcSocketPath,
  stopPlayback,
} from '../../src/playback.js'
import { registerPlayRoute } from '../../src/playRoute.js'
import { getCookieHeader, isBbcRelatedUrl } from '../../src/cookieJar.js'
import { wirePlayer, type PlayerWiring } from '../support/playerWiring.js'
import type { Resolver } from '../../src/resolver/index.js'
import type { Resolved } from '../../src/types.js'

// A pc/cvid `connection.href`: Akamai-signed (hdnea token in the query).
const SIGNED_HREF =
  'https://vod-dash-uk.live.cf.md.bbci.co.uk/usp/auth/vod/piff_abr_full_audio/a1b2c3/vf_p0abc123.ism/pc_hd_abr_v2.mpd?hdnea=st=1700000000~exp=1700021600~acl=/*~hmac=deadbeef'

const RESOLVED: Resolved = {
  tier: 'tier3',
  title: 'In Our Time: The Tudors',
  stream_url: SIGNED_HREF,
  programme_id: 'b006qykl',
  episode_pid: 'p0abc123',
}

const resolver = {
  resolveContent: vi.fn(async () => RESOLVED),
  searchAudio: vi.fn(async () => { throw new Error('not expected') }),
} as unknown as Resolver

let app: FastifyInstance
let zoneDir: string
let wiring: PlayerWiring | null = null

beforeAll(() => {
  zoneDir = mkdtempSync(join(tmpdir(), 'mpv-no-auth-'))
  app = Fastify()
  registerPlayRoute(app, { resolver })
  initAudioOut('alsa')
  initPlaybackDevice(undefined)
  initMpvIpcSocketPath(fakeMpv.socketPath)
})

afterAll(() => {
  rmSync(zoneDir, { recursive: true, force: true })
})

afterEach(async () => {
  wiring?.unwire()
  wiring = null
  await drive(stopPlayback())
  vi.useRealTimers()
  fakeMpv.reset()
})

describe('content-resolution: signed URL handed to mpv carries no auth', () => {
  // spec: content-resolution/mpv-plays-the-signed-url-without-cookies-or-headers
  it('POST /play spawns mpv with the signed href and no cookies, headers or other auth config; the cookie jar is never read', async () => {
    // Precondition: this host is one the default cookie attach targets.
    expect(isBbcRelatedUrl(SIGNED_HREF)).toBe(true)
    wiring = await wirePlayer({ audioOut: 'alsa', zoneStatePath: join(zoneDir, 'zone.json') })
    useFakeClock()

    let done = false
    const pending = app.inject({ method: 'POST', url: '/play', payload: { kind: 'audio', name: 'in our time' } })
      .then((r) => { done = true; return r })
    const child = await fakeMpv.waitForChild(1)
    await child.waitForCommand((c) => c.command?.[0] === 'observe_property' && c.command?.[2] === 'media-title')
    await flushIo()
    child.play()
    while (!done) {
      child.tickPlaybackTime(1)
      await advance(100)
    }
    expect((await pending).statusCode).toBe(200)

    // mpv plays exactly the signed URL ...
    expect(child.url).toBe(SIGNED_HREF)
    // ... with no --cookies flag, no Authorization header, no other auth-bearing config.
    const flags = child.args.slice(0, -1)
    for (const a of flags) {
      expect(a).not.toMatch(/cookie|header|authori[sz]ation|bearer|user-agent|referr?er|netrc|password|ytdl|tls-|proxy/i)
    }
    expect(child.args.join(' ')).not.toContain('SECRET')

    // The resolver's cookie jar is not passed to mpv: never read, not in the env.
    expect(getCookieHeader).not.toHaveBeenCalled()
    expect(JSON.stringify(spawnOptionsSeen)).not.toContain('SECRET')
    expect(JSON.stringify(spawnOptionsSeen)).not.toMatch(/cookie/i)
  })
})
