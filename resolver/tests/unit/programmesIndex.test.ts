import { describe, it, expect, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { phoneticEncode, type Logger } from '../../src/catalog/directory.js'
import {
  parseAzPage,
  buildProgrammesIndex,
  preferredOf,
  type AzPage,
  type ProgrammesIndexEntry,
} from '../../src/catalog/programmesIndex.js'

const FIXTURE_PATH = join(__dirname, 'fixtures', 'azPlayerLetterP.json')
const fixtureRaw = readFileSync(FIXTURE_PATH, 'utf8')
const FIXTURE_C_PATH = join(__dirname, 'fixtures', 'azPlayerLetterC.json')
const fixtureCRaw = readFileSync(FIXTURE_C_PATH, 'utf8')

function noopLogger(): Logger {
  return { warn: vi.fn(), info: vi.fn() }
}

function page(raw: unknown): AzPage {
  const parsed = parseAzPage(JSON.stringify(raw))
  if (!parsed) throw new Error('synthetic page failed to parse — fix the test, not the module')
  return parsed
}

/**
 * Minimal synthetic A–Z row in the real envelope shape. `outer` is the inverted
 * A–Z display title, which the builder must NOT read.
 */
function row(opts: {
  outer?: string
  title?: unknown
  pid?: unknown
  type?: string
  serviceType?: unknown
  serviceId?: unknown
  ownership?: unknown
  first_broadcast_date?: unknown
}): unknown {
  const programme: Record<string, unknown> = {
    type: opts.type ?? 'brand',
    pid: 'pid' in opts ? opts.pid : 'b00000001',
    title: 'title' in opts ? opts.title : 'A Synthetic Brand',
    first_broadcast_date:
      'first_broadcast_date' in opts ? opts.first_broadcast_date : '2020-01-01T00:00:00Z',
  }
  if ('ownership' in opts) {
    programme.ownership = opts.ownership
  } else {
    programme.ownership = {
      service: {
        type: 'serviceType' in opts ? opts.serviceType : 'radio',
        id: 'serviceId' in opts ? opts.serviceId : 'bbc_radio_four',
        key: 'radio4',
        title: 'BBC Radio 4',
      },
    }
  }
  return { title: opts.outer ?? String(programme.title ?? ''), letter: 'p', programme }
}

function azPage(rows: unknown[], overrides: Record<string, unknown> = {}): AzPage {
  return page({
    atoz: { page: 1, limit: 30, total: rows.length, offset: 0, tleo_titles: rows, ...overrides },
  })
}

function entry(over: Partial<ProgrammesIndexEntry> = {}): ProgrammesIndexEntry {
  return {
    programme_id: 'b00000001',
    title: 'Something',
    kind: 'brand',
    network_id: 'bbc_radio_four',
    first_broadcast_date: '2020-01-01T00:00:00Z',
    title_phonetic: phoneticEncode('Something'),
    ...over,
  }
}

// ---------------------------------------------------------------------------
// Task 2.5 — parseAzPage
// ---------------------------------------------------------------------------

describe('parseAzPage', () => {
  it('parses the real captured letter-p page and carries the pagination fields', () => {
    const parsed = parseAzPage(fixtureRaw)
    expect(parsed).not.toBeNull()
    // `total` is what the crawler paginates against; page/limit/offset let it
    // decide when `offset + returned >= total`.
    expect(parsed?.total).toBe(643)
    expect(parsed?.limit).toBe(30)
    expect(parsed?.page).toBe(1)
    expect(parsed?.offset).toBe(0)
    expect(parsed?.tleo_titles).toHaveLength(30)
  })

  it('returns null for malformed JSON (a page is skipped, not fatal)', () => {
    expect(parseAzPage('{not json')).toBeNull()
  })

  it('returns null for an empty object', () => {
    expect(parseAzPage('{}')).toBeNull()
  })

  it('returns null when tleo_titles is not an array', () => {
    expect(parseAzPage(JSON.stringify({ atoz: { page: 1, tleo_titles: 'nope' } }))).toBeNull()
    expect(parseAzPage(JSON.stringify({ atoz: { page: 1 } }))).toBeNull()
  })
})

// ---------------------------------------------------------------------------
// Task 2.1 / 2.2 — the real fixture
// ---------------------------------------------------------------------------

// Verified against the capture: the 30 rows are radio/brand 7, radio/series 1,
// radio/episode 7, tv/brand 8, tv/series 4, tv/episode 3.
const FIXTURE_RADIO_BRANDS = [
  'm0027967', // P.O.V.
  'm001xfj3', // P's and Q's
  'p06n9m6v', // Pace Setter
  'm001zxsh', // Paddy McGuinness
  'b006rbnm', // Page to Performance
  'p0336c74', // Pains of Glass
  'b007w024', // Panjabi Hit Squad
]
const FIXTURE_RADIO_SERIES = ['m000j2tz'] // Pandemic 1918

describe('buildProgrammesIndex over the real letter-p capture', () => {
  const fixturePage = () => {
    const p = parseAzPage(fixtureRaw)
    if (!p) throw new Error('fixture failed to parse')
    return p
  }

  // spec: content-resolution/radio-brands-and-series-are-indexed-everything-else-is-dropped
  it('indexes exactly the 7 radio brands and 1 radio series', () => {
    const index = buildProgrammesIndex([fixturePage()], noopLogger())
    expect(index.size).toBe(8)
    for (const pid of [...FIXTURE_RADIO_BRANDS, ...FIXTURE_RADIO_SERIES]) {
      expect(index.has(pid)).toBe(true)
    }
    expect([...index.values()].filter((e) => e.kind === 'brand')).toHaveLength(7)
    expect([...index.values()].filter((e) => e.kind === 'series')).toHaveLength(1)
  })

  // spec: content-resolution/radio-brands-and-series-are-indexed-everything-else-is-dropped
  it('drops the 7 radio episodes, keeping their radio siblings', () => {
    const index = buildProgrammesIndex([fixturePage()], noopLogger())
    // 'The P Word' and 'The Panama Papers' are bare radio episodes: they would
    // otherwise compete with their own parents inside the high-confidence band.
    expect(index.has('m0015vdx')).toBe(false)
    expect(index.has('b075pz83')).toBe(false)
    expect(index.has('m000mqnl')).toBe(false)
    // …while the radio brands on the same page survive.
    expect(index.has('m001xfj3')).toBe(true)
  })

  // spec: content-resolution/radio-brands-and-series-are-indexed-everything-else-is-dropped
  it('drops all 15 television entries, keeping the radio ones', () => {
    const index = buildProgrammesIndex([fixturePage()], noopLogger())
    expect(index.has('p09cwbzf')).toBe(false) // tv/brand "The Pact"
    expect(index.has('b006t14n')).toBe(false) // tv/brand "Panorama"
    expect(index.has('m000f9xw')).toBe(false) // tv/brand "The Pale Horse"
    expect([...index.values()].map((e) => e.title)).not.toContain('The Pact')
    // Paired positive: the filter is not just returning an empty map.
    expect(index.size).toBe(8)
    expect(index.get('b006rbnm')?.title).toBe('Page to Performance')
  })

  it('maps every field of a known radio series entry', () => {
    const index = buildProgrammesIndex([fixturePage()], noopLogger())
    const e = index.get('m000j2tz')
    expect(e).toEqual({
      programme_id: 'm000j2tz',
      title: 'Pandemic 1918',
      kind: 'series',
      network_id: 'bbc_radio_four',
      first_broadcast_date: '2020-05-15T11:00:00+01:00',
      title_phonetic: phoneticEncode('Pandemic 1918'),
    })
  })

  it('renders a null first_broadcast_date as the empty string', () => {
    const index = buildProgrammesIndex([fixturePage()], noopLogger())
    // 'Pains of Glass' carries first_broadcast_date: null in the capture.
    expect(index.get('p0336c74')?.first_broadcast_date).toBe('')
  })

  it('holds no inverted A–Z display title', () => {
    const index = buildProgrammesIndex([fixturePage()], noopLogger())
    const titles = [...index.values()].map((e) => e.title)
    // Paired positive first: a purely negative assertion here would pass against
    // an empty index, which is the failure mode this suite must not admit.
    expect(index.size).toBe(8)
    expect(titles).toContain('Panjabi Hit Squad')
    // Pins rule 2 generally, not by example: nothing in the index may look like
    // the inverted outer display string.
    for (const t of titles) expect(t).not.toMatch(/, The$/)
    // The five inverted display titles this page carries, none in inverted form.
    // NB: none of these five survives the radio-brand/series filter, so this
    // test cannot by itself pin rule 2 — the letter-c capture does that.
    for (const inverted of [
      'P Word, The',
      'Pact, The',
      'Pain of Emotion, The',
      'Pale Horse, The',
      'Panama Papers, The',
    ]) {
      expect(titles).not.toContain(inverted)
    }
  })

  it('logs no malformed-entry warning for a clean capture', () => {
    const logger = noopLogger()
    const index = buildProgrammesIndex([fixturePage()], logger)
    // Paired positive: silence only means something if the build did work.
    expect(index.size).toBe(8)
    expect(logger.warn).not.toHaveBeenCalled()
  })
})

// ---------------------------------------------------------------------------
// Task 2.8 — the second real fixture, letter `c`
//
// The letter-p capture cannot pin rule 2 (title comes from the NESTED
// `programme.title`, not the inverted outer A–Z display title): every one of its
// five inverted rows is either a bare radio episode or television, so all five
// are filtered out before a title is ever read. The letter-c capture was taken
// specifically to close that hole — it carries five inverted rows that ARE radio
// brands/series and therefore DO reach the title assignment.
// ---------------------------------------------------------------------------

// Verified against the capture: the 30 rows are radio/brand 8, radio/series 4,
// radio/episode 5, tv/brand 6, tv/episode 5, and two rows whose
// `ownership.service.type` is literally null (one brand, one episode).
const FIXTURE_C_RADIO_BRANDS = [
  'p030s6fq', // C'est Le Moment
  'm001xwqx', // Café Hope
  'b007jdfl', // Caithream Ciùil
  'p03cgmw5', // The Calendar        <- inverted outer "Calendar, The"
  'p0ccnffs', // Call Coppard
  'p0frw494', // Call Jonathan Pie
  'b09gnnn6', // A Call to Art       <- inverted outer "Call to Art, A"
  'm000kxjp', // The Call Up         <- inverted outer "Call Up, The"
]
const FIXTURE_C_RADIO_SERIES = [
  'm000fp5h', // The Californian Century               <- "Californian Century, The"
  'p07snlvs', // The Call of the Wild by Jack London   <- "Call of the Wild by Jack London, The"
  'm0012smr', // Call to Kabul
  'b00j188w', // Call Yourself a Feminist
]

// The five rows this capture exists for: radio brand/series whose outer A–Z
// display title is inverted and whose nested title is not. Note that the
// inversion is NOT always `, The` — `"Call to Art, A"` inverts an indefinite
// article — so a regex assertion narrowed to `/, The$/` would miss it.
const FIXTURE_C_INVERTED: Array<[string, string, string]> = [
  ['p03cgmw5', 'Calendar, The', 'The Calendar'],
  ['m000fp5h', 'Californian Century, The', 'The Californian Century'],
  ['p07snlvs', 'Call of the Wild by Jack London, The', 'The Call of the Wild by Jack London'],
  ['b09gnnn6', 'Call to Art, A', 'A Call to Art'],
  ['m000kxjp', 'Call Up, The', 'The Call Up'],
]

describe('buildProgrammesIndex over the real letter-c capture', () => {
  const fixtureCPage = () => {
    const p = parseAzPage(fixtureCRaw)
    if (!p) throw new Error('letter-c fixture failed to parse')
    return p
  }

  it('parses the capture and carries its pagination fields', () => {
    const parsed = parseAzPage(fixtureCRaw)
    expect(parsed).not.toBeNull()
    expect(parsed?.total).toBe(874)
    expect(parsed?.limit).toBe(30)
    expect(parsed?.page).toBe(1)
    expect(parsed?.offset).toBe(0)
    expect(parsed?.tleo_titles).toHaveLength(30)
  })

  it('indexes exactly the 8 radio brands and 4 radio series', () => {
    const index = buildProgrammesIndex([fixtureCPage()], noopLogger())
    expect(index.size).toBe(12)
    for (const pid of [...FIXTURE_C_RADIO_BRANDS, ...FIXTURE_C_RADIO_SERIES]) {
      expect(index.has(pid)).toBe(true)
    }
    expect([...index.values()].filter((e) => e.kind === 'brand')).toHaveLength(8)
    expect([...index.values()].filter((e) => e.kind === 'series')).toHaveLength(4)
  })

  // REAL-DATA rule-2 test. Its synthetic twin below isolates the same rule from
  // fixture churn; this one proves the rule holds on the live endpoint's shape.
  // spec: content-resolution/titles-come-from-the-nested-programme-already-un-inverted
  it('un-inverts by reading the nested title on five real radio brand/series rows', () => {
    const index = buildProgrammesIndex([fixtureCPage()], noopLogger())
    // Paired positive: a purely negative assertion would pass on an empty index.
    expect(index.size).toBe(12)
    for (const [pid, inverted, nested] of FIXTURE_C_INVERTED) {
      expect(index.get(pid)?.title).toBe(nested)
      expect([...index.values()].map((e) => e.title)).not.toContain(inverted)
    }
    // General form of the rule, not just the five by name. Covers both article
    // inversions the source uses.
    for (const t of [...index.values()].map((e) => e.title)) {
      expect(t).not.toMatch(/, (The|A|An)$/)
    }
  })

  it('drops the 18 non-survivors: 5 radio episodes, 11 television rows, 2 null-ownership rows', () => {
    const index = buildProgrammesIndex([fixtureCPage()], noopLogger())
    for (const pid of [
      // radio/episode — a bare episode competes with its own parent.
      'p03jrk9n', // Caffeine
      'b05mr9m9', // California: Paradise Lost
      'b08hlnjq', // A Call from Joybubbles   (inverted outer, still dropped)
      'b014gjvz', // The Call of the Arab Spring
      'm0004f5s', // Call Yourself an Impartial Journalist?
      // tv/brand
      'p02b4mhc', // C'Mon Midffild
      'p0lw80vc', // Caban Banana Gareth
      'p04774vb', // Cacamwnci
      'p057t4hl', // Caeau Cymru
      'p0hsbp88', // Cais Quinnell
      'p0118t80', // Call the Midwife
      // tv/episode
      'm002np5m', // Caileag nan Eun
      'm002gv2z', // Cairo Conspiracy
      'm002qzz0', // Caitlin Hanna: Trafficked in Belfast
      'm000qxbw', // Calamity Jane
      'b07w92d9', // The Call of the Pipes
    ]) {
      expect(index.has(pid)).toBe(false)
    }
    expect(index.size).toBe(12)
  })

  // Rule 3 on REAL data. Both these rows carry `ownership.service` with a
  // literally-null `type` (BBC Somali TV, BBC webonly) — exactly the shape the
  // synthetic null-ownership test models. Previously that rule was pinned only
  // synthetically; keep BOTH, since the synthetic one also covers the absent-
  // `ownership` and null-`service` variants this capture happens not to contain.
  it('drops the two rows whose ownership.service.type is null', () => {
    const index = buildProgrammesIndex([fixtureCPage()], noopLogger())
    expect(index.has('w13xttqt')).toBe(false) // brand, BBC Somali TV
    expect(index.has('p07t5mp9')).toBe(false) // episode, BBC webonly
    // Paired positive: well-formed radio rows on the same page survive.
    expect(index.get('m001xwqx')?.title).toBe('Café Hope')
    expect(index.size).toBe(12)
  })

  it('maps every field of a known inverted radio brand entry', () => {
    const index = buildProgrammesIndex([fixtureCPage()], noopLogger())
    expect(index.get('b09gnnn6')).toEqual({
      programme_id: 'b09gnnn6',
      title: 'A Call to Art',
      kind: 'brand',
      network_id: 'bbc_radio_four',
      first_broadcast_date: '2017-11-14T11:30:00Z',
      title_phonetic: phoneticEncode('A Call to Art'),
    })
  })

  it('logs no malformed-entry warning for a clean capture', () => {
    const logger = noopLogger()
    const index = buildProgrammesIndex([fixtureCPage()], logger)
    expect(index.size).toBe(12)
    expect(logger.warn).not.toHaveBeenCalled()
  })
})

// ---------------------------------------------------------------------------
// Task 2.8 — both real captures in one call
//
// This is the shape the group-3 crawler uses: it accumulates every fetched page
// and hands the whole array to `buildProgrammesIndex` once.
// ---------------------------------------------------------------------------

describe('buildProgrammesIndex over both real captures at once', () => {
  it('indexes the union of the two pages: 8 from p plus 12 from c', () => {
    const p = parseAzPage(fixtureRaw)
    const c = parseAzPage(fixtureCRaw)
    if (!p || !c) throw new Error('fixtures failed to parse')
    const logger = noopLogger()
    const index = buildProgrammesIndex([p, c], logger)

    expect(index.size).toBe(20)
    // Both pages contributed; the PIDs are disjoint, so nothing collapses.
    expect(index.has('b006rbnm')).toBe(true) // p: Page to Performance
    expect(index.get('m000fp5h')?.title).toBe('The Californian Century') // c
    expect(logger.warn).not.toHaveBeenCalled()
  })
})

// ---------------------------------------------------------------------------
// Task 2.3 — synthetic cases the fixture cannot show
// ---------------------------------------------------------------------------

describe('buildProgrammesIndex — synthetic cases', () => {
  // SYNTHETIC rule-2 test. Role: isolate the rule from fixture churn — the
  // letter-c capture that pins rule 2 on real data comes from a live endpoint
  // that will drift, and this page cannot. Keep both.
  // spec: content-resolution/titles-come-from-the-nested-programme-already-un-inverted
  it('takes the title from the nested programme, never the inverted outer one', () => {
    const index = buildProgrammesIndex(
      [azPage([row({ outer: 'Pact, The', title: 'The Pact', pid: 'p0radio01' })])],
      noopLogger(),
    )
    expect(index.get('p0radio01')?.title).toBe('The Pact')
    expect([...index.values()].map((e) => e.title)).not.toContain('Pact, The')
  })

  // spec: content-resolution/a-pid-listed-under-several-letters-yields-one-entry
  it('yields one entry for a PID appearing under two letters', () => {
    const a = azPage([row({ pid: 'b00dupe1', title: 'Duplicated Show' })])
    const b = azPage([row({ pid: 'b00dupe1', title: 'Duplicated Show' })], { page: 2, offset: 30 })
    const index = buildProgrammesIndex([a, b], noopLogger())
    expect(index.size).toBe(1)
    expect(index.get('b00dupe1')?.title).toBe('Duplicated Show')
  })

  // The test above collapses two BYTE-IDENTICAL rows, so it cannot say which one
  // won. This one pins the answer: dedup is last-write-wins, and `preferredOf`
  // is deliberately NOT consulted for a same-PID collision (it arbitrates
  // same-TITLE-different-PID collisions, a different problem — see the module
  // comment). Pinned rather than left accidental because the 878 measured
  // duplicate PIDs were never checked for payload divergence, so a future
  // divergence would otherwise change behaviour silently.
  it('is last-write-wins when two rows share a PID but differ', () => {
    const first = azPage([
      row({ pid: 'b00dupe2', title: 'Under A', serviceId: 'bbc_radio_four', first_broadcast_date: '2001-01-01T00:00:00Z' }),
    ])
    const second = azPage(
      [row({ pid: 'b00dupe2', title: 'Under B', serviceId: 'bbc_radio_two', first_broadcast_date: '2020-01-01T00:00:00Z' })],
      { page: 2, offset: 30 },
    )
    const index = buildProgrammesIndex([first, second], noopLogger())
    expect(index.size).toBe(1)
    expect(index.get('b00dupe2')).toMatchObject({
      title: 'Under B',
      network_id: 'bbc_radio_two',
      first_broadcast_date: '2020-01-01T00:00:00Z',
    })

    // …and the reverse order gives the other row, which is what makes this
    // last-write-wins rather than "the newer date wins".
    const reversed = buildProgrammesIndex([second, first], noopLogger())
    expect(reversed.get('b00dupe2')).toMatchObject({
      title: 'Under A',
      network_id: 'bbc_radio_four',
    })
  })

  // SYNTHETIC rule-3 test. Role: cover the absent-`ownership` and null-`service`
  // variants; the letter-c capture pins the null-`service.type` variant on real
  // data but contains neither of the other two. Keep both.
  // spec: content-resolution/radio-brands-and-series-are-indexed-everything-else-is-dropped
  it('drops entries whose ownership service is null, absent, or has a null type', () => {
    const index = buildProgrammesIndex(
      [
        azPage([
          row({ pid: 'b00null01', ownership: { service: null } }),
          row({ pid: 'b00null02', ownership: undefined }),
          row({ pid: 'b00null03', serviceType: null }),
          row({ pid: 'b00keep01', title: 'A Kept Radio Brand' }),
        ]),
      ],
      noopLogger(),
    )
    expect(index.has('b00null01')).toBe(false)
    expect(index.has('b00null02')).toBe(false)
    expect(index.has('b00null03')).toBe(false)
    // Paired positive: the well-formed radio row on the same page survives.
    expect(index.get('b00keep01')?.title).toBe('A Kept Radio Brand')
    expect(index.size).toBe(1)
  })

  // spec: content-resolution/malformed-entries-are-skipped-not-fatal
  it('skips, counts and logs entries missing a PID or a title, indexing the rest', () => {
    const logger = noopLogger()
    const index = buildProgrammesIndex(
      [
        azPage([
          row({ pid: undefined, title: 'No PID Here' }),
          row({ pid: '', title: 'Empty PID' }),
          row({ pid: 'b00notitle', title: undefined }),
          row({ pid: 'b00good01', title: 'A Well Formed Brand' }),
        ]),
      ],
      logger,
    )
    expect(index.size).toBe(1)
    expect(index.get('b00good01')?.title).toBe('A Well Formed Brand')
    expect(index.has('b00notitle')).toBe(false)
    expect(logger.warn).toHaveBeenCalledTimes(1)
    expect(logger.warn).toHaveBeenCalledWith(expect.stringContaining('3'))
  })

  it('renders an absent first_broadcast_date and an absent network id as empty strings', () => {
    const index = buildProgrammesIndex(
      [
        azPage([
          row({ pid: 'b00nodate', first_broadcast_date: undefined, serviceId: undefined }),
        ]),
      ],
      noopLogger(),
    )
    expect(index.get('b00nodate')?.first_broadcast_date).toBe('')
    expect(index.get('b00nodate')?.network_id).toBe('')
  })

  it('keeps series as well as brands', () => {
    const index = buildProgrammesIndex(
      [azPage([row({ pid: 'b00series1', title: 'A Series', type: 'series' })])],
      noopLogger(),
    )
    expect(index.get('b00series1')?.kind).toBe('series')
  })
})

// ---------------------------------------------------------------------------
// Task 2.4 — preferredOf
// ---------------------------------------------------------------------------

describe('preferredOf', () => {
  const brand = entry({ programme_id: 'brandpid', kind: 'brand', first_broadcast_date: '2001-01-01T00:00:00Z' })
  const series = entry({ programme_id: 'seriespid', kind: 'series', first_broadcast_date: '2020-01-01T00:00:00Z' })

  // spec: content-resolution/a-title-matching-several-pids-resolves-by-kind-then-recency
  it('prefers a brand over a series regardless of argument order', () => {
    // Deliberately gives the series the more recent date: kind outranks recency.
    expect(preferredOf(brand, series)).toBe(brand)
    expect(preferredOf(series, brand)).toBe(brand)
  })

  // spec: content-resolution/a-title-matching-several-pids-resolves-by-kind-then-recency
  it('prefers the more recent first_broadcast_date within the same kind, both ways round', () => {
    const older = entry({ programme_id: 'older', first_broadcast_date: '2010-05-01T00:00:00Z' })
    const newer = entry({ programme_id: 'newer', first_broadcast_date: '2024-05-01T00:00:00Z' })
    expect(preferredOf(older, newer)).toBe(newer)
    expect(preferredOf(newer, older)).toBe(newer)
  })

  it('prefers a dated entry over a dateless one, both ways round', () => {
    const dated = entry({ programme_id: 'dated', first_broadcast_date: '2010-05-01T00:00:00Z' })
    const dateless = entry({ programme_id: 'dateless', first_broadcast_date: '' })
    expect(preferredOf(dated, dateless)).toBe(dated)
    expect(preferredOf(dateless, dated)).toBe(dated)
  })

  it('prefers a dated entry over one with an unparseable date', () => {
    const dated = entry({ programme_id: 'dated', first_broadcast_date: '2010-05-01T00:00:00Z' })
    const junk = entry({ programme_id: 'junk', first_broadcast_date: 'not-a-date' })
    expect(preferredOf(dated, junk)).toBe(dated)
    expect(preferredOf(junk, dated)).toBe(dated)
  })

  it('is stable when both are dateless — returns a, so caller iteration order decides', () => {
    const a = entry({ programme_id: 'a', first_broadcast_date: '' })
    const b = entry({ programme_id: 'b', first_broadcast_date: '' })
    expect(preferredOf(a, b)).toBe(a)
    expect(preferredOf(b, a)).toBe(b)
  })

  it('is stable when the dates are equal', () => {
    const a = entry({ programme_id: 'a', first_broadcast_date: '2015-01-01T00:00:00Z' })
    const b = entry({ programme_id: 'b', first_broadcast_date: '2015-01-01T00:00:00Z' })
    expect(preferredOf(a, b)).toBe(a)
    expect(preferredOf(b, a)).toBe(b)
  })
})
