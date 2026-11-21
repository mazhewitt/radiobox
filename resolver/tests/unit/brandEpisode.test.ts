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
  // spec: content-resolution/a-brand-candidate-plays-via-the-json-path-with-no-browser-call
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

  // 2. last.json non-200 → children.json fallback, then null; playlist.json
  // never called. A 404 from last.json is one of the ways that route fails to
  // name a child, so it earns the fallback like any other.
  it('returns null when last.json returns 404 and the children fallback finds nothing', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: false, status: 404 })
      .mockResolvedValueOnce({ ok: false, status: 404 })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toBeNull()
    expect(fetchMock).toHaveBeenCalledTimes(2)
    expect(fetchMock.mock.calls.map(call => call[0])).toEqual([
      `${BBC_BASE_URL}/programmes/m002zhnx/episodes/last.json`,
      `${BBC_BASE_URL}/programmes/m002zhnx/children.json`,
    ])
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
  // spec: content-resolution/a-child-with-no-expiry-date-is-still-playable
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

// ── children.json fallback ────────────────────────────────────────────────────
//
// `episodes/last.json` returns the last *broadcast*. Podcast-native and
// online-only brands were never broadcast, so it answers `{"broadcasts":[]}`
// for them even though they have perfectly playable children. Measured over a
// 300-brand sample (2026-07-28): the last.json route alone wins 65.3% of the
// time, and falling back to `children.json` recovers 91 of the 104 misses,
// taking the combined rate to 95.7%.

describe('resolveBrandEpisodeVpid — children.json fallback', () => {
  const childrenUrl = (pid: string) => `${BBC_BASE_URL}/programmes/${pid}/children.json`
  const lastUrl = (pid: string) => `${BBC_BASE_URL}/programmes/${pid}/episodes/last.json`
  const playlistUrl = (pid: string) => `${BBC_BASE_URL}/programmes/${pid}/playlist.json`

  /** Shorthand for one entry in `children.programmes`. */
  function child(pid: string, opts: {
    available?: boolean
    until?: string | null
    start?: string | null
    broadcast?: string | null
    title?: string
  } = {}) {
    return {
      type: 'episode',
      pid,
      title: opts.title ?? `Episode ${pid}`,
      is_available_mediaset_pc_sd: opts.available ?? true,
      ...('until' in opts ? { available_until: opts.until } : {}),
      ...('start' in opts ? { actual_start: opts.start } : {}),
      ...('broadcast' in opts ? { first_broadcast_date: opts.broadcast } : {}),
    }
  }

  function childrenJson(programmes: unknown[], total?: number) {
    return {
      children: {
        page: 1,
        total: total ?? programmes.length,
        limit: 50,
        offset: 0,
        programmes,
      },
    }
  }

  /** Offsets from now, so no absolute date literal ever enters a fixture. */
  const daysOut = (n: number) => new Date(Date.now() + n * 86_400_000).toISOString()
  const daysAgo = (n: number) => daysOut(-n)

  const urlsRequested = () => fetchMock.mock.calls.map(call => call[0])

  // 1. Empty broadcasts → children.json → playable child → playlist.json
  // spec: content-resolution/a-brand-with-no-broadcasts-resolves-via-the-children-list
  it('falls back to children.json when last.json has no broadcasts', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([child('p0g9xhrt', { until: FUTURE })])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toEqual({
      vpid: 'm002zhnw',
      episodePid: 'p0g9xhrt',
      title: 'Episode p0g9xhrt',
    })
    expect(urlsRequested()).toEqual([
      lastUrl('p0g9wbvb'),
      childrenUrl('p0g9wbvb'),
      playlistUrl('p0g9xhrt'),
    ])
  })

  // 2. last.json child fails the mediaset gate → fallback still runs
  // spec: content-resolution/a-brand-with-no-broadcasts-resolves-via-the-children-list
  it('falls back to children.json when the last.json child fails the mediaset gate', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonUnavailable) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([child('p0aaaaaa', { until: FUTURE })])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toMatchObject({ vpid: 'm002zhnw', episodePid: 'p0aaaaaa' })
    expect(urlsRequested()).toEqual([
      lastUrl('p0g9wbvb'),
      childrenUrl('p0g9wbvb'),
      playlistUrl('p0aaaaaa'),
    ])
  })

  // 2b. last.json child is expired → fallback still runs
  it('falls back to children.json when the last.json child has expired', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonPastExpiry) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([child('p0bbbbbb', { until: FUTURE })])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toMatchObject({ episodePid: 'p0bbbbbb' })
  })

  // 3. Pick rule, dated. Document order is NOT a recency signal at all:
  // `children.json` is ordered reverse-alphabetically by title (measured across
  // Pause For Thought, Meridian, The Archive Hour). So the fixture below is
  // deliberately non-monotonic and neither "first" nor "last" passes.
  it('picks the playable child with the greatest available_until, not the first or last', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([
          child('p0first', { until: daysOut(10) }),
          child('p0newest', { until: daysOut(300) }),
          child('p0middle', { until: daysOut(40) }),
          child('p0last', { until: daysOut(5) }),
        ])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toMatchObject({ episodePid: 'p0newest' })
    expect(urlsRequested()[2]).toBe(playlistUrl('p0newest'))
  })

  // 3b. The greatest date must be picked from PLAYABLE children only — an
  // expired child with a far-future-looking position must not win, and an
  // unavailable one must not either.
  it('ignores unplayable children when picking the greatest available_until', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([
          child('p0blocked', { until: daysOut(900), available: false }),
          child('p0wanted', { until: daysOut(20) }),
          child('p0expired', { until: PAST }),
        ])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toMatchObject({ episodePid: 'p0wanted' })
  })

  // 3c. `actual_start` is a real signal on these children, not always null as
  // first assumed — it is populated on Pause For Thought, Meridian and AFC
  // Bournemouth. It decides when nothing carries `available_until`, which is
  // the common case: of the 91 brands the fallback recovers, only 4 have any
  // playable child with a parseable `available_until`.
  it('picks the greatest actual_start when no child carries an available_until', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([
          child('p0old', { start: daysAgo(30) }),
          child('p0newest', { start: daysAgo(2) }),
          child('p0oldest', { start: daysAgo(90) }),
        ])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p015nm0y')

    expect(result).toMatchObject({ episodePid: 'p0newest' })
    expect(urlsRequested()[2]).toBe(playlistUrl('p0newest'))
  })

  // 3d. Priority, not merger. Each child resolves to exactly ONE signal —
  // `available_until` → `actual_start` → `first_broadcast_date`, first
  // parseable wins — and then the greatest of those single values is picked.
  // The fixture is built so that comparing only `available_until` picks
  // p0untilonly and comparing only `actual_start` picks p0bothfields; the
  // priority rule picks neither.
  // spec: content-resolution/a-brand-with-no-broadcasts-resolves-via-the-children-list
  it('resolves each child to one signal by priority, then picks the greatest', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([
          // available_until wins the priority, so the far-future actual_start
          // is never this child's signal.
          child('p0bothfields', { until: daysOut(5), start: daysOut(900) }),
          child('p0untilonly', { until: daysOut(20) }),
          child('p0startonly', { start: daysOut(60) }),
        ])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p015nm0y')

    expect(result).toMatchObject({ episodePid: 'p0startonly' })
    expect(urlsRequested()[2]).toBe(playlistUrl('p0startonly'))
  })

  // 3e. The same priority, stated as a two-child head-to-head: a child whose
  // available_until is later beats one whose actual_start is later.
  it('lets available_until outrank actual_start when both are present', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([
          child('p0loser', { until: daysOut(10), start: daysOut(900) }),
          child('p0winner', { until: daysOut(20) }),
        ])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p015nm0y')

    expect(result).toMatchObject({ episodePid: 'p0winner' })
  })

  // 3f. `first_broadcast_date` is the last resort of the three (populated on
  // The Archive Hour, among others).
  it('picks the greatest first_broadcast_date when it is the only signal present', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([
          child('p0older', { broadcast: daysAgo(400) }),
          child('p0newest', { broadcast: daysAgo(9) }),
          child('p0oldest', { broadcast: daysAgo(4000) }),
        ])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('b006qmtp')

    expect(result).toMatchObject({ episodePid: 'p0newest' })
  })

  // 3g. A field present but unparseable does not consume the child's turn —
  // priority is over the first *parseable* value, so it falls through.
  it('falls through to the next signal when a higher-priority one is unparseable', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([
          // p0plain is FIRST in document order deliberately: an implementation
          // that lets the junk value consume p0junk's turn leaves p0junk with
          // no signal, and p0plain wins on both the signal and the tie-break.
          child('p0plain', { start: daysOut(30) }),
          child('p0junk', { until: 'not-a-date', start: daysOut(600) }),
        ])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p015nm0y')

    expect(result).toMatchObject({ episodePid: 'p0junk' })
  })

  // 4. Pick rule, no signal at all → document order first. This is an ARBITRARY
  // choice, not a newest-first one: `children.json` is ordered
  // reverse-alphabetically by title, so the first entry is simply the
  // alphabetically-last title. It is a tie-break to return *something*
  // playable, and the test name should not pretend otherwise.
  it('falls back to an arbitrary child — document order first — when no signal is present', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([
          child('p0one'),
          child('p0two'),
          child('p0three'),
        ])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toMatchObject({ episodePid: 'p0one' })
    expect(urlsRequested()[2]).toBe(playlistUrl('p0one'))
  })

  // 5. Mixed: a dated child beats an earlier dateless one
  it('prefers the greatest-dated child over an earlier dateless one', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([
          child('p0nodate', { until: null }),
          child('p0dated', { until: daysOut(60) }),
          child('p0alsonodate'),
        ])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toMatchObject({ episodePid: 'p0dated' })
  })

  // 6. No playable children → null, and playlist.json is never fetched
  // spec: content-resolution/no-playable-child-anywhere-falls-through-to-the-browser
  it('returns null and skips playlist.json when no child is playable', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([
          child('p0no1', { available: false }),
          child('p0no2', { until: PAST }),
        ])),
      })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toBeNull()
    expect(urlsRequested()).toEqual([lastUrl('p0g9wbvb'), childrenUrl('p0g9wbvb')])
  })

  // 7. children.json non-200 → null
  // spec: content-resolution/no-playable-child-anywhere-falls-through-to-the-browser
  it('returns null when children.json returns a non-200', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({ ok: false, status: 404 })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toBeNull()
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  // 7b. children.json unparseable body → null, does not reject
  it('returns null when children.json body cannot be parsed', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.reject(new Error('bad json')) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toBeNull()
  })

  // 8. No pagination: page 1 only, whatever `total` says. `b006qj9z` has 6,295
  // children across 126 pages — walking them on a play turn is unacceptable
  // latency, and such brands succeed on the last.json route anyway.
  // spec: content-resolution/a-brand-with-no-broadcasts-resolves-via-the-children-list
  it('does not paginate when total exceeds the page limit', async () => {
    const fifty = Array.from({ length: 50 }, (_, i) => child(`p0page${i}`, { until: daysOut(i + 1) }))

    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(childrenJson(fifty, 300)) })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toMatchObject({ episodePid: 'p0page49' })
    expect(urlsRequested().filter(u => u === childrenUrl('p0g9wbvb'))).toHaveLength(1)
    expect(fetchMock).toHaveBeenCalledTimes(3)
  })

  // 9. The no-fallback case: last.json found the right child, and the failure
  // is downstream. Re-picking from children.json would answer a question that
  // was already answered correctly.
  it('does not fall back when last.json succeeded and only playlist.json failed', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonAvailable) })
      .mockResolvedValueOnce({ ok: false, status: 404 })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toBeNull()
    expect(urlsRequested()).not.toContain(childrenUrl('m002zhnx'))
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  // 10. Happy path untouched: a good last.json child never triggers the fallback
  it('never fetches children.json when last.json yields a playable child', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonAvailable) })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('m002zhnx')

    expect(result).toMatchObject({ vpid: 'm002zhnw' })
    expect(urlsRequested()).toEqual([
      lastUrl('m002zhnx'),
      playlistUrl('m002zhnx'),
    ])
  })

  // 10b. A THROWN failure from last.json — a dropped connection — must reach
  // the fallback exactly like a null return does. This is the likeliest
  // real-world failure of the two, so it is the one that must not silently skip
  // the fallback.
  // spec: content-resolution/a-brand-with-no-broadcasts-resolves-via-the-children-list
  it('falls back to children.json after a last.json network error', async () => {
    fetchMock
      .mockRejectedValueOnce(new Error('network down'))
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([child('p0rescued', { until: FUTURE })])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toMatchObject({ vpid: 'm002zhnw', episodePid: 'p0rescued' })
    expect(urlsRequested()).toEqual([
      lastUrl('p0g9wbvb'),
      childrenUrl('p0g9wbvb'),
      playlistUrl('p0rescued'),
    ])
  })

  // 10c. Same for the abort the timeout schedules: a hung last.json spends its
  // 1.5 s and then the fallback still gets its turn.
  // spec: content-resolution/a-brand-with-no-broadcasts-resolves-via-the-children-list
  it('falls back to children.json after a last.json timeout abort', async () => {
    const abort = new DOMException('The operation was aborted.', 'AbortError')

    fetchMock
      .mockRejectedValueOnce(abort)
      .mockResolvedValueOnce({
        ok: true,
        json: () => Promise.resolve(childrenJson([child('p0rescued', { start: daysOut(1) })])),
      })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(playlistJsonAvailable) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toMatchObject({ episodePid: 'p0rescued' })
    expect(urlsRequested()).toContain(childrenUrl('p0g9wbvb'))
  })

  // 10d. The asymmetry that makes 10b/10c safe: a throw from children.json has
  // nothing left to fall back to, so it collapses to null without rejecting and
  // without a further request.
  // spec: content-resolution/no-playable-child-anywhere-falls-through-to-the-browser
  it('returns null without rejecting when children.json itself throws', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockRejectedValueOnce(new Error('network down'))

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toBeNull()
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  // 11. Structurally broken children payloads collapse to null, never a throw.
  it('returns null when children.json has no programmes array', async () => {
    fetchMock
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(lastJsonEmptyBroadcasts) })
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve({ children: { total: 0 } }) })

    const result = await resolveBrandEpisodeVpid('p0g9wbvb')

    expect(result).toBeNull()
  })
})
