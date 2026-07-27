/**
 * Unit tests for `resolveBrandEpisodeVpid` — resolves a brand PID to the
 * playable episode vpid via the BBC Programmes last.json / playlist.json
 * endpoints.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

import { resolveBrandEpisodeVpid } from '../../src/resolver/brandEpisode.js'

// ── Network isolation ─────────────────────────────────────────────────────────

// Stub `global.fetch` to prevent real network I/O in every test.
// Individual tests override with `mockResolvedValueOnce` / `mockRejectedValueOnce`
// on top of this baseline.
const BBC_BASE_URL = 'https://www.bbc.co.uk'

let fetchMock: ReturnType<typeof vi.spyOn>

beforeEach(() => {
  fetchMock = vi.spyOn(global, 'fetch')
})

afterEach(() => {
  vi.restoreAllMocks()
})

// ── Fixtures ───────────────────────────────────────────────────────────────────

// Expiry dates are derived from the clock, never hardcoded: the real API's
// `available_until` is ~30 days out, so a literal date would silently turn the
// happy-path fixture into an EXPIRED one once that date passes, and the suite
// would start failing for a reason that has nothing to do with the code.
const FUTURE = new Date(Date.now() + 30 * 86_400_000).toISOString()
const PAST = new Date(Date.now() - 86_400_000).toISOString()

// Realistic last.json: an available episode with display_titles
const lastJsonAvailable = {
  broadcasts: [{
    start: '2026-07-27T17:00:00+01:00',
    service: { type: 'radio', id: 'bbc_radio_four' },
    programme: {
      type: 'episode',
      pid: 'm002zhnx',
      title: 'Bordeaux wildfires just 9 miles from city\'s outskirts',
      media_type: 'audio',
      duration: 3540,
      display_titles: {
        title: 'PM',
        subtitle: 'Bordeaux wildfires just 9 miles from city\'s outskirts',
      },
      available_until: FUTURE,
      is_available_mediaset_pc_sd: true,
    },
  }],
}

// Realistic playlist.json: a default available version with a vpid
const playlistJsonAvailable = {
  statsObject: {
    parentPID: 'm002zhnx',
    parentPIDType: 'episode',
  },
  defaultAvailableVersion: {
    pid: 'm002zhnw',
    types: ['Original'],
    smpConfig: {
      title: 'PM, Bordeaux wildfires...',
      items: [{ vpid: 'm002zhnw', kind: 'radioProgramme', duration: 3540 }],
    },
  },
  allAvailableVersions: [],
}

// last.json with empty broadcasts
const lastJsonEmptyBroadcasts = { broadcasts: [] }

// last.json with unavailable episode
const lastJsonUnavailable = {
  broadcasts: [{
    programme: {
      pid: 'm002zhnx',
      display_titles: { title: 'PM' },
      is_available_mediaset_pc_sd: false,
    },
  }],
}

// last.json with past available_until
const lastJsonPastExpiry = {
  broadcasts: [{
    programme: {
      pid: 'm002zhnx',
      display_titles: { title: 'PM' },
      is_available_mediaset_pc_sd: true,
      available_until: PAST,
    },
  }],
}

// playlist.json with null defaultAvailableVersion
const playlistJsonNoVersion = {
  statsObject: {},
  defaultAvailableVersion: null,
  allAvailableVersions: [],
}

// ── Tests ──────────────────────────────────────────────────────────────────────

describe('resolveBrandEpisodeVpid', () => {
  // 1. Happy path
  it('returns { vpid, episodePid, title } on full success', async () => {
    const expectedUrl1 = `${BBC_BASE_URL}/programmes/m002zhnx/episodes/last.json`
    const expectedUrl2 = `${BBC_BASE_URL}/programmes/m002zhnx/playlist.json`

    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonAvailable) })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toEqual({
      vpid: 'm002zhnw',
      episodePid: 'm002zhnx',
      title: 'PM — Bordeaux wildfires just 9 miles from city\'s outskirts',
    })
    expect(fetchMock).toHaveBeenCalledWith(expectedUrl1, expect.anything())
    expect(fetchMock).toHaveBeenCalledWith(expectedUrl2, expect.anything())
  })

  // 2. last.json non-200 → null; playlist.json never called
  it('returns null when last.json returns 404', async () => {
    fetchMock.mockResolvedValueOnce({ ok: false, status: 404 })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toBeNull()
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  // 3. Empty broadcasts → null
  it('returns null when broadcasts is empty', async () => {
    fetchMock.mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toBeNull()
  })

  // 4. is_available_mediaset_pc_sd false → null
  it('returns null when episode is not available for mediaset', async () => {
    fetchMock.mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonUnavailable) })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toBeNull()
  })

  // 5. available_until in the past → null
  it('returns null when available_until is in the past', async () => {
    fetchMock.mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonPastExpiry) })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toBeNull()
  })

  // 6. available_until null but is_available_mediaset_pc_sd true → proceeds
  it('does not reject when available_until is null but episode is available', async () => {
    const lastJsonNullExpiry = {
      broadcasts: [{
        programme: {
          pid: 'm002zhnx',
          display_titles: { title: 'PM' },
          is_available_mediaset_pc_sd: true,
          available_until: null,
        },
      }],
    }

    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonNullExpiry) })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toEqual({
      vpid: 'm002zhnw',
      episodePid: 'm002zhnx',
      title: 'PM',
    })
  })

  // 7. playlist.json non-200 → null
  it('returns null when playlist.json returns 404', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonAvailable) })
      .mockResolvedValueOnce({ ok: false, status: 404 })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toBeNull()
  })

  // 8. playlist.json defaultAvailableVersion null → null
  it('returns null when playlist.json has no defaultAvailableVersion', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonAvailable) })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonNoVersion) })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toBeNull()
  })

  // 8b. A malformed available_until must fail OPEN, not closed. BBC has never
  // been seen to emit one, so this pins the deliberate choice rather than
  // leaving it incidental: an unparseable date is a data quirk, and refusing to
  // play over it would be a worse outcome than playing something expired.
  it('treats an unparseable available_until as no expiry rather than rejecting', async () => {
    const lastJsonJunkExpiry = {
      broadcasts: [{
        programme: {
          pid: 'm002zhnx',
          display_titles: { title: 'PM' },
          is_available_mediaset_pc_sd: true,
          available_until: 'not-a-date',
        },
      }],
    }

    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonJunkExpiry) })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toMatchObject({ vpid: 'm002zhnw' })
  })

  // 8c. Title fallback of last resort: no display_titles and no title at all.
  // The brand pid is a poor title, but it is better than `undefined` reaching
  // the spoken confirmation — and this is the only test that reaches that line.
  it('falls back to the brand pid when the child carries no title at all', async () => {
    const lastJsonNoTitle = {
      broadcasts: [{
        programme: { pid: 'm002zhnx', is_available_mediaset_pc_sd: true },
      }],
    }

    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonNoTitle) })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('b006qskw')

    expect(result).toMatchObject({ title: 'b006qskw' })
  })

  // 9. Network error → null, does not reject
  it('handles network errors gracefully without rejecting', async () => {
    fetchMock.mockRejectedValueOnce(new Error('network down'))

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toBeNull()
  })

  // 10. Env var override: RADIOBOX_PROGRAMMES_BASE_URL changes the base URL
  it('honours RADIOBOX_PROGRAMMES_BASE_URL env var override', async () => {
    // The base URL is read once at module load, so the override only takes
    // effect for a freshly-imported copy of the module.
    vi.resetModules()
    process.env.RADIOBOX_PROGRAMMES_BASE_URL = 'https://example.com'
    try {
    const { resolveBrandEpisodeVpid } = await import('../../src/resolver/brandEpisode.js')

    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonAvailable) })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toEqual({
      vpid: 'm002zhnw',
      episodePid: 'm002zhnx',
      title: 'PM — Bordeaux wildfires just 9 miles from city\'s outskirts',
    })
    expect(fetchMock).toHaveBeenCalledWith(
      'https://example.com/programmes/m002zhnx/episodes/last.json',
      expect.anything(),
    )
    expect(fetchMock).toHaveBeenCalledWith(
      'https://example.com/programmes/m002zhnx/playlist.json',
      expect.anything(),
    )
    } finally {
      // Restore unconditionally — a failed assertion above must not leak the
      // override into whatever test runs next in this file.
      delete process.env.RADIOBOX_PROGRAMMES_BASE_URL
      vi.resetModules()
    }
  })
})
