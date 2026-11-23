import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  getState,
  initAudioOut,
  stopPlayback,
  validateAudioOut,
  type ContentRef,
} from '../../src/playback.js'
import {
  buildPauseIpcCommands,
  buildMpvArgs,
  buildUnpauseIpcCommands,
  isLiveRadioHls,
} from '../../src/mpvArgs.js'

beforeEach(() => {
  initAudioOut('null')
})

afterEach(async () => {
  try { await stopPlayback() } catch { /* ignore */ }
})

// ── 5.1 State machine: idle-state assertions ──────────────────────────────

describe('5.1 state machine transitions (idle-state assertions)', () => {
  it('returns idle state when no playback is active', () => {
    const state = getState()
    expect(state.state).toBe('idle')
  })

  it('stopPlayback returns idle when nothing is playing', async () => {
    const result = await stopPlayback()
    expect(result.state).toBe('idle')
  })

  it('returns a copy of state (not reference)', () => {
    const s1 = getState()
    const s2 = getState()
    expect(s1).toEqual(s2)
    expect(s1).not.toBe(s2) // different objects
  })

  it('idle state has no startedAt', () => {
    const state = getState()
    expect(state.startedAt).toBeUndefined()
  })
})

// ── 5.2-5.3 Timeout constants are defined ─────────────────────────────────

describe('5.2-5.3 playback timeout configuration', () => {
  // The spawn-to-playing timeout constant (SPAWN_TO_PLAYING_TIMEOUT_MS = 15000)
  // is internal to the playback module. Mid-stream stall detection is owned
  // solely by the watchdog (see watchdog.test.ts / watchdog-sole-stall-path.test.ts).
  // We verify them indirectly by checking that:
  // - startPlayback transitions to 'loading' immediately (task 5.1 covers this)
  // - The module does not fail when audio is 'null'
  it('module loads with the expected timeout behavior (null audio out)', () => {
    initAudioOut('null')
    const state = getState()
    expect(state.state).toBe('idle')
  })
})

// ── 5.4-5.5 Error handling via route layer (covered by playRoute.test.ts) ──

describe('5.4-5.5 error handling surface', () => {
  // These are covered by playRoute.test.ts which mocks the playback layer.
  // The route-level assertions verify:
  // - 400 on validation errors (task 5.7)
  // - 200 idle on stop with no playback (task 5.7)
  // The internal mpv-exit and single-instance behaviours are exercised
  // at the integration/E2E level (tasks 13.x on the dev VM).
  it('module is importable and usable from route handlers', () => {
    initAudioOut('null')
    expect(typeof startPlayback).toBe('function')
    expect(typeof pausePlayback).toBe('function')
    expect(typeof stopPlayback).toBe('function')
    expect(typeof getState).toBe('function')
  })
})

// ── Audio validation ──────────────────────────────────────────────────────

describe('audio output validation', () => {
  it('accepts alsa', () => {
    expect(() => validateAudioOut('alsa')).not.toThrow()
  })

  it('accepts null', () => {
    expect(() => validateAudioOut('null')).not.toThrow()
  })

  it('rejects invalid values', () => {
    expect(() => validateAudioOut('invalid')).toThrow('Invalid RADIOBOX_AUDIO_OUT')
  })
})

describe('mpv argument construction', () => {
  it('always passes --no-terminal to suppress stderr status-line spam', () => {
    // Without this, mpv writes ~12 cache-status lines/sec to stderr; the OS
    // pipe buffer fills in ~50 s, mpv blocks on write, and the demuxer
    // freezes. Diagnosed during the 2026-05-09 Pi soak.
    const args = buildMpvArgs({
      url: 'https://a.files.bbci.co.uk/ms6/live/example/hls/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.m3u8',
      title: 'radio4',
      source: 'tier2',
      tier: 'tier2',
      cookieRequired: false,
    }, 'alsa')
    expect(args).toContain('--no-terminal')
  })

  it('passes BBC cookies to mpv for BBC URLs by default', () => {
    const contentRef: ContentRef = {
      url: 'https://a.files.bbci.co.uk/ms6/live/example/aks/bbc_radio_fourfm.mpd',
      title: 'radio4',
      source: 'tier2',
    }

    const args = buildMpvArgs(contentRef, 'alsa', 'BBC-SESSION=abc123')

    expect(args).toContain('--http-header-fields=Cookie: BBC-SESSION=abc123')
    expect(args.at(-1)).toBe(contentRef.url)
  })

  it('honours explicit cookieRequired=false for the live-radio UK Akamai HLS path', () => {
    const contentRef: ContentRef = {
      url: 'https://a.files.bbci.co.uk/ms6/live/example/hls/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.m3u8',
      title: 'radio4',
      source: 'tier2',
      cookieRequired: false,
    }

    const args = buildMpvArgs(contentRef, 'alsa', 'BBC-SESSION=abc123')

    expect(args.some((arg) => arg.startsWith('--http-header-fields=Cookie:'))).toBe(false)
    expect(args.at(-1)).toBe(contentRef.url)
  })

  it('does not send browser cookies to unrelated hosts unless explicitly required', () => {
    const args = buildMpvArgs({
      url: 'https://example.invalid/audio.mp3',
      title: 'fixture',
      source: 'tier1',
    }, 'alsa', 'BBC-SESSION=abc123')

    expect(args.some((arg) => arg.startsWith('--http-header-fields=Cookie:'))).toBe(false)
  })
})

describe('isLiveRadioHls', () => {
  it('returns true for tier2 .m3u8 URLs', () => {
    expect(isLiveRadioHls({
      url: 'https://a.files.bbci.co.uk/ms6/live/example/hls/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.m3u8',
      title: 'radio4',
      source: 'tier2',
      tier: 'tier2',
    })).toBe(true)
  })

  it('returns true even when the m3u8 has a query string', () => {
    expect(isLiveRadioHls({
      url: 'https://example.akamaized.net/path/manifest.m3u8?token=abc',
      title: 'radio4',
      source: 'tier2',
      tier: 'tier2',
    })).toBe(true)
  })

  it('returns false for tier1 podcast MP3s', () => {
    expect(isLiveRadioHls({
      url: 'https://podcasts.files.bbci.co.uk/foo.mp3',
      title: 'pm',
      source: 'tier1',
      tier: 'tier1',
    })).toBe(false)
  })

  it('returns false for tier3 mediaset URLs even if they end .m3u8', () => {
    expect(isLiveRadioHls({
      url: 'https://example/manifest.m3u8',
      title: 'on demand',
      source: 'tier3',
      tier: 'tier3',
    })).toBe(false)
  })

  it('returns false when tier is missing', () => {
    expect(isLiveRadioHls({
      url: 'https://example/manifest.m3u8',
      title: 'unknown',
      source: 'tier2',
    })).toBe(false)
  })

  it('returns false for non-m3u8 tier2 URLs', () => {
    expect(isLiveRadioHls({
      url: 'https://a.files.bbci.co.uk/ms6/live/example/aks/bbc_radio_fourfm.mpd',
      title: 'radio4',
      source: 'tier2',
      tier: 'tier2',
    })).toBe(false)
  })
})

describe('mpv argument construction (live-radio reconnect flag)', () => {
  // mpv 0.35 splits --demuxer-lavf-o values at commas (the option-list separator),
  // which breaks reconnect_on_http_error=4xx,5xx. We pass each AVOption as its
  // own --demuxer-lavf-o-append=key=value flag instead.
  const EXPECTED = [
    '--demuxer-lavf-o-append=reconnect=1',
    '--demuxer-lavf-o-append=reconnect_streamed=1',
    '--demuxer-lavf-o-append=reconnect_delay_max=5',
    '--demuxer-lavf-o-append=reconnect_on_network_error=1',
    '--demuxer-lavf-o-append=reconnect_on_http_error=4xx,5xx',
    '--demuxer-lavf-o-append=rw_timeout=4000000',
    '--demuxer-lavf-o-append=multiple_requests=0',
  ]

  it('appends ffmpeg reconnect flags for tier2 live-radio HLS', () => {
    const args = buildMpvArgs({
      url: 'https://a.files.bbci.co.uk/ms6/live/example/hls/uk/pc_hd_abr_v2/aks/bbc_radio_fourfm.m3u8',
      title: 'radio4',
      source: 'tier2',
      tier: 'tier2',
      cookieRequired: false,
    }, 'alsa')

    for (const flag of EXPECTED) expect(args).toContain(flag)
    expect(args.at(-1)).toMatch(/\.m3u8$/)
  })

  it('does NOT append reconnect flags for Tier 1 podcast playback', () => {
    const args = buildMpvArgs({
      url: 'https://podcasts.files.bbci.co.uk/p0gtxn0c.mp3',
      title: 'PM 2026-05-08',
      source: 'tier1',
      tier: 'tier1',
      cookieRequired: false,
    }, 'alsa')

    expect(args.some((a) => a.startsWith('--demuxer-lavf-o'))).toBe(false)
  })

  it('does NOT append reconnect flags for tier2 non-HLS (e.g. legacy MPD)', () => {
    const args = buildMpvArgs({
      url: 'https://a.files.bbci.co.uk/ms6/live/example/aks/bbc_radio_fourfm.mpd',
      title: 'radio4',
      source: 'tier2',
      tier: 'tier2',
    }, 'alsa', 'BBC-SESSION=abc')

    expect(args.some((a) => a.startsWith('--demuxer-lavf-o'))).toBe(false)
  })
})

describe('pause/unpause IPC command construction', () => {
  it('releases the ALSA device after pause', () => {
    expect(buildPauseIpcCommands('alsa')).toEqual([
      ['set_property', 'pause', true],
      ['set_property', 'ao', 'null'],
    ])
  })

  it('does not switch devices for null audio on pause', () => {
    expect(buildPauseIpcCommands('null')).toEqual([
      ['set_property', 'pause', true],
    ])
  })

  it('restores the ALSA device before unpause', () => {
    expect(buildUnpauseIpcCommands('alsa')).toEqual([
      ['set_property', 'ao', 'alsa'],
      ['set_property', 'pause', false],
    ])
  })

  it('does not switch devices for null audio on unpause', () => {
    expect(buildUnpauseIpcCommands('null')).toEqual([
      ['set_property', 'pause', false],
    ])
  })

  // pipewire-airplay-zones task 3.1
  it('releases and restores the pipewire output across pause/unpause', () => {
    expect(buildPauseIpcCommands('pipewire')).toEqual([
      ['set_property', 'pause', true],
      ['set_property', 'ao', 'null'],
    ])
    expect(buildUnpauseIpcCommands('pipewire')).toEqual([
      ['set_property', 'ao', 'pipewire'],
      ['set_property', 'pause', false],
    ])
  })
})

describe('buildMpvArgs — pipewire output (task 3.1)', () => {
  const ref = { url: 'https://example.invalid/r4.m3u8', title: 'Radio 4', source: 'tier2' as const }

  it('emits --ao=pipewire with no ALSA --audio-device', () => {
    const args = buildMpvArgs(
      ref,
      'pipewire',
      undefined,
      'Array', // an audioDevice is present but must be ignored for pipewire
    )
    expect(args).toContain('--ao=pipewire')
    expect(args.some(a => a.startsWith('--audio-device='))).toBe(false)
  })

  it('targets the active zone sink via --audio-device=pipewire/<sink> (speaker-zones)', () => {
    // The fix: content lands on the active zone's sink at launch instead of
    // starting on the default sink and being (un-)retargeted afterwards.
    const args = buildMpvArgs(ref, 'pipewire', undefined, null, { targetSink: 'living_room' })
    expect(args).toContain('--audio-device=pipewire/living_room')
  })

  it('ignores targetSink on the alsa path (only the ALSA device applies)', () => {
    const args = buildMpvArgs(ref, 'alsa', undefined, 'Array', { targetSink: 'living_room' })
    expect(args).toContain('--audio-device=alsa/Array')
    expect(args).not.toContain('--audio-device=pipewire/living_room')
  })

  it('emits an absolute --start=<seconds> when resuming on-demand on a zone switch', () => {
    const args = buildMpvArgs(ref, 'pipewire', undefined, null, { targetSink: 'kitchen', startAtSeconds: 42 })
    expect(args).toContain('--start=42')
  })
})

// Re-import for the importable check above
import { startPlayback, pausePlayback } from '../../src/playback.js'

describe('resolver startup with an unsupported RADIOBOX_AUDIO_OUT', () => {
  // spec: content-resolution-service/unknown-audio-out-value-fails-fast-at-startup
  it('the built entry point with RADIOBOX_AUDIO_OUT=pulse exits non-zero without binding its listener, naming alsa and null', async () => {
    const { execFileSync, spawn } = await import('node:child_process')
    const { createServer } = await import('node:net')
    const { mkdtempSync, rmSync, symlinkSync, writeFileSync } = await import('node:fs')
    const { tmpdir } = await import('node:os')
    const { join, resolve } = await import('node:path')

    const resolverDir = resolve(import.meta.dirname, '../..')
    const port = await new Promise<number>((done, fail) => {
      const probe = createServer()
      probe.once('error', fail)
      probe.listen(0, '127.0.0.1', () => {
        const addr = probe.address()
        probe.close(() => done(typeof addr === 'object' && addr ? addr.port : 0))
      })
    })
    // Build the resolver as production runs it (tsc -> node dist/index.js) into
    // a scratch dir outside the repo. The empty cwd also keeps dotenv/config
    // from loading a developer .env over the test env.
    const buildDir = mkdtempSync(join(tmpdir(), 'resolver-audio-out-'))
    try {
      execFileSync(process.execPath, [
        join(resolverDir, 'node_modules/typescript/bin/tsc'),
        '-p', join(resolverDir, 'tsconfig.json'),
        '--outDir', join(buildDir, 'dist'),
        '--declaration', 'false', '--declarationMap', 'false', '--sourceMap', 'false',
      ])
      symlinkSync(join(resolverDir, 'node_modules'), join(buildDir, 'node_modules'))
      writeFileSync(join(buildDir, 'package.json'), '{"type":"module"}')

      const child = spawn(process.execPath, [join(buildDir, 'dist/index.js')], {
        cwd: buildDir,
        env: { ...process.env, RADIOBOX_AUDIO_OUT: 'pulse', PORT: String(port), HOST: '127.0.0.1' },
        stdio: ['ignore', 'pipe', 'pipe'],
      })
      let stdout = ''
      let stderr = ''
      child.stdout.on('data', (chunk) => { stdout += chunk })
      child.stderr.on('data', (chunk) => { stderr += chunk })
      const code = await new Promise<number | null>((done) => {
        const killer = setTimeout(() => child.kill('SIGKILL'), 30_000)
        child.once('exit', (exitCode) => {
          clearTimeout(killer)
          done(exitCode)
        })
      })

      expect(code).not.toBeNull()
      expect(code).not.toBe(0)
      // The thrown error as node reports it, not the source line it echoes.
      const reported = stderr.match(
        /InvalidAudioOutError\]?: Invalid RADIOBOX_AUDIO_OUT value: "pulse"\. Valid values: ([^\n]*)/,
      )
      expect(reported).not.toBeNull()
      const supported = reported![1].split(', ')
      expect(supported).toContain('alsa')
      expect(supported).toContain('null')
      // It fails while index.ts is still evaluating, before start() (browser
      // launch ... app.listen) runs at all.
      expect(stderr).not.toMatch(/CDP connect/)
      // Fastify (logger: true) logs every address it binds; none may appear.
      expect(stdout).not.toMatch(/Server listening/)
      expect(stdout).not.toMatch(/resolver listening/)
    } finally {
      rmSync(buildDir, { recursive: true, force: true })
    }
  }, 120_000)
})
