/**
 * Characterisation test for the two in-memory lookup legs of mergedSearch:
 * `tier1Search` (directory catalog) and `programmesIndexSearch` (programmes
 * A–Z index). Pins their FULL ordered candidate lists over a fixed fixture
 * corpus so that extracting the shared best-token + phonetic + dedupe
 * algorithm cannot drift ranking, tie-breaks, phonetic flags or `source`
 * labelling. Expected values are inline (not a snapshot file) so any change
 * is a visible diff.
 *
 * Each candidate is rendered as [programme_id, title, href, source, phonetic].
 */
import { describe, it, expect, beforeAll, afterAll } from 'vitest'
import {
  __searchLegsForTest,
  setCatalogCache,
  setProgrammesIndex,
} from '../../src/mergedSearch.js'
import { phoneticEncode, type CatalogEntry } from '../../src/catalog/directory.js'
import type { ProgrammesIndexEntry } from '../../src/catalog/programmesIndex.js'
import type { Candidate } from '../../src/resolver/vpidExtraction.js'

const { tier1Search, programmesIndexSearch } = __searchLegsForTest

function cat(pid: string, title: string, lastPublishDate = ''): CatalogEntry {
  return {
    programme_id: pid,
    title,
    feed_url: `https://podcasts.files.bbci.co.uk/${pid}.rss`,
    network_id: 'radio4',
    last_publish_date: lastPublishDate,
    title_phonetic: phoneticEncode(title),
  }
}

function idx(
  pid: string,
  title: string,
  kind: 'brand' | 'series' = 'brand',
  firstBroadcast = '',
): ProgrammesIndexEntry {
  return {
    programme_id: pid,
    title,
    kind,
    network_id: 'bbc_radio_four',
    first_broadcast_date: firstBroadcast,
    title_phonetic: phoneticEncode(title),
  }
}

// Directory catalog: near-duplicates (same title, different freshness),
// phonetic near-misses, short ambiguous names, non-Latin titles.
const CATALOG: CatalogEntry[] = [
  cat('b006qykl', 'In Our Time', '2026-07-02T09:00:00+0100'),
  cat('b006qnmr', 'Desert Island Discs', '2026-06-30T09:00:00+0100'),
  cat('b006qj8q', 'Farming Today', '2026-07-01T06:00:00+0100'),
  cat('b006qshd', 'More or Less', '2025-09-27T06:00:00+0100'),
  cat('p02nrss1', 'More or Less', '2026-07-01T09:00:00+0100'),
  cat('b006qskw', 'PM', '2026-07-01T18:00:00+0100'),
  cat('p0f2wxyz', 'FIT ज़िंदगी', '2026-07-01T09:00:00+0100'),
  cat('b000aaaa', 'Sunday Worship Extra', '2026-07-02T09:00:00+0100'),
  cat('b000bbbb', 'Sunday Worship Servis', '2026-07-01T09:00:00+0100'),
  cat('b006qk11', 'Less Ordinary', '2026-05-01T09:00:00+0100'),
  cat('b01klvhq', 'The Kitchen Cabinet', '2026-06-01T09:00:00+0100'),
  cat('b006r4wn', 'The Archers', ''),
  cat('b006qfvv', 'The Food Programme', 'not-a-date'),
  cat('p02pc9pj', 'The Infinite Monkey Cage', '2026-06-15T09:00:00+0100'),
  cat('b00snr0w', 'Just a Minute', '2026-06-20T09:00:00+0100'),
  cat('p05k5bq0', 'Just a Minute Extra', '2026-06-21T09:00:00+0100'),
]

// Programmes index: brand vs series collisions, dated vs dateless ties,
// genuine ties broken by PID, phonetic near-misses.
const INDEX: ProgrammesIndexEntry[] = [
  idx('b006qptc', 'The World at One', 'brand', '1965-10-04'),
  idx('b006qptd', 'The World at One', 'series', '2020-01-01'),
  idx('m000fp5h', 'The Californian Century', 'series', '2020-06-01'),
  idx('b006qj9z', 'Today', 'brand', '1957-10-28'),
  idx('b000aaaa', 'Sunday Service', 'brand'),
  idx('b000bbbb', 'Sunday Service', 'brand'),
  idx('b000cccc', 'Sunday Servis', 'brand', '2001-01-01'),
  idx('p02nrss1', 'More or Less', 'brand', '2001-01-01'),
  idx('b006qk11', 'Less Ordinary', 'brand', '2010-01-01'),
  idx('b000zzzz', 'Countdown', 'brand'),
  idx('b01klvhq', 'The Kitchen Cabinet', 'brand', '2012-01-01'),
  idx('b0000001', 'Moral Maze', 'brand', '1990-01-01'),
  idx('b0000002', 'Moral Mazes', 'series', '1991-01-01'),
  idx('b0000003', 'Front Row', 'brand', '1998-01-01'),
  idx('b0000004', 'Front Rowe', 'brand', '1999-01-01'),
  idx('b0000005', 'PM', 'brand'),
]

const QUERIES = [
  'In Our Time',
  'in our time',
  'more or less',
  'moral less',
  'PM',
  'pam',
  'FIT ज़िंदगी',
  'sunday worship',
  'sunday worship servis',
  'sunday service',
  'sunday servees',
  'the world at one',
  'world at one',
  'today',
  'farming today',
  'kitchen cabinet',
  'kitchin cabbinet',
  'front row',
  'moral maze',
  'just a minute',
  'infinite monkey',
  'archers',
  'food programme',
  'less ordinary',
  'countdown',
  'zzzz qqqq',
  '',
  'b006qykl',
  'p002vsmz',
  'b006qskw',
  'm000fp5h',
]

type Row = [string, string, string, string, boolean]
function render(cands: Candidate[]): Row[] {
  return cands.map(c => [c.programme_id, c.title, c.href, c.source, c.phonetic as boolean])
}

const EXPECTED: Record<string, { tier1: Row[]; index: Row[] }> = {
  "In Our Time": {
    tier1: [
      ["b006qykl", "In Our Time", "/sounds/brand/b006qykl", "tier1", false],
    ],
    index: [],
  },
  "in our time": {
    tier1: [
      ["b006qykl", "In Our Time", "/sounds/brand/b006qykl", "tier1", false],
    ],
    index: [],
  },
  "more or less": {
    tier1: [
      ["p02nrss1", "More or Less", "/sounds/brand/p02nrss1", "tier1", false],
    ],
    index: [
      ["p02nrss1", "More or Less", "/sounds/brand/p02nrss1", "tier3", false],
    ],
  },
  "moral less": {
    tier1: [
      ["b006qk11", "Less Ordinary", "/sounds/brand/b006qk11", "tier1", false],
      ["p02nrss1", "More or Less", "/sounds/brand/p02nrss1", "tier1", true],
    ],
    index: [
      ["b006qk11", "Less Ordinary", "/sounds/brand/b006qk11", "tier3", false],
      ["p02nrss1", "More or Less", "/sounds/brand/p02nrss1", "tier3", true],
    ],
  },
  "PM": {
    tier1: [
      ["b006qskw", "PM", "/sounds/brand/b006qskw", "tier1", false],
    ],
    index: [
      ["b0000005", "PM", "/sounds/brand/b0000005", "tier3", false],
    ],
  },
  "pam": {
    tier1: [],
    index: [],
  },
  "FIT ज़िंदगी": {
    tier1: [
      ["p0f2wxyz", "FIT ज़िंदगी", "/sounds/brand/p0f2wxyz", "tier1", false],
    ],
    index: [],
  },
  "sunday worship": {
    tier1: [
      ["b000aaaa", "Sunday Worship Extra", "/sounds/brand/b000aaaa", "tier1", false],
    ],
    index: [
      ["b000cccc", "Sunday Servis", "/sounds/brand/b000cccc", "tier3", false],
    ],
  },
  "sunday worship servis": {
    tier1: [
      ["b000bbbb", "Sunday Worship Servis", "/sounds/brand/b000bbbb", "tier1", false],
    ],
    index: [
      ["b000cccc", "Sunday Servis", "/sounds/brand/b000cccc", "tier3", false],
    ],
  },
  "sunday service": {
    tier1: [
      ["b000aaaa", "Sunday Worship Extra", "/sounds/brand/b000aaaa", "tier1", false],
    ],
    index: [
      ["b000aaaa", "Sunday Service", "/sounds/brand/b000aaaa", "tier3", false],
    ],
  },
  "sunday servees": {
    tier1: [
      ["b000aaaa", "Sunday Worship Extra", "/sounds/brand/b000aaaa", "tier1", false],
    ],
    index: [
      ["b000cccc", "Sunday Servis", "/sounds/brand/b000cccc", "tier3", false],
    ],
  },
  "the world at one": {
    tier1: [],
    index: [
      ["b006qptc", "The World at One", "/sounds/brand/b006qptc", "tier3", false],
    ],
  },
  "world at one": {
    tier1: [],
    index: [
      ["b006qptc", "The World at One", "/sounds/brand/b006qptc", "tier3", false],
    ],
  },
  "today": {
    tier1: [
      ["b006qj8q", "Farming Today", "/sounds/brand/b006qj8q", "tier1", false],
    ],
    index: [
      ["b006qj9z", "Today", "/sounds/brand/b006qj9z", "tier3", false],
    ],
  },
  "farming today": {
    tier1: [
      ["b006qj8q", "Farming Today", "/sounds/brand/b006qj8q", "tier1", false],
    ],
    index: [
      ["b006qj9z", "Today", "/sounds/brand/b006qj9z", "tier3", false],
    ],
  },
  "kitchen cabinet": {
    tier1: [
      ["b01klvhq", "The Kitchen Cabinet", "/sounds/brand/b01klvhq", "tier1", false],
    ],
    index: [
      ["b01klvhq", "The Kitchen Cabinet", "/sounds/brand/b01klvhq", "tier3", false],
    ],
  },
  "kitchin cabbinet": {
    tier1: [
      ["b01klvhq", "The Kitchen Cabinet", "/sounds/brand/b01klvhq", "tier1", true],
    ],
    index: [
      ["b01klvhq", "The Kitchen Cabinet", "/sounds/brand/b01klvhq", "tier3", true],
    ],
  },
  "front row": {
    tier1: [],
    index: [
      ["b0000003", "Front Row", "/sounds/brand/b0000003", "tier3", false],
    ],
  },
  "moral maze": {
    tier1: [],
    index: [
      ["b0000001", "Moral Maze", "/sounds/brand/b0000001", "tier3", false],
    ],
  },
  "just a minute": {
    tier1: [
      ["b00snr0w", "Just a Minute", "/sounds/brand/b00snr0w", "tier1", false],
    ],
    index: [],
  },
  "infinite monkey": {
    tier1: [
      ["p02pc9pj", "The Infinite Monkey Cage", "/sounds/brand/p02pc9pj", "tier1", false],
    ],
    index: [],
  },
  "archers": {
    tier1: [
      ["b006r4wn", "The Archers", "/sounds/brand/b006r4wn", "tier1", false],
    ],
    index: [],
  },
  "food programme": {
    tier1: [
      ["b006qfvv", "The Food Programme", "/sounds/brand/b006qfvv", "tier1", false],
    ],
    index: [],
  },
  "less ordinary": {
    tier1: [
      ["b006qk11", "Less Ordinary", "/sounds/brand/b006qk11", "tier1", false],
    ],
    index: [
      ["b006qk11", "Less Ordinary", "/sounds/brand/b006qk11", "tier3", false],
    ],
  },
  "countdown": {
    tier1: [],
    index: [
      ["b000zzzz", "Countdown", "/sounds/brand/b000zzzz", "tier3", false],
    ],
  },
  "zzzz qqqq": {
    tier1: [],
    index: [],
  },
  "": {
    tier1: [],
    index: [],
  },
  "b006qykl": {
    tier1: [
      ["b006qykl", "In Our Time", "/sounds/brand/b006qykl", "tier1", false],
    ],
    index: [],
  },
  "p002vsmz": {
    tier1: [
      ["p002vsmz", "p002vsmz", "/sounds/brand/p002vsmz", "tier3", false],
    ],
    index: [],
  },
  "b006qskw": {
    tier1: [
      ["b006qskw", "PM", "/sounds/brand/b006qskw", "tier1", false],
    ],
    index: [],
  },
  "m000fp5h": {
    tier1: [
      ["m000fp5h", "m000fp5h", "/sounds/brand/m000fp5h", "tier3", false],
    ],
    index: [],
  },
}

describe('mergedSearch lookup legs — characterisation', () => {
  beforeAll(() => {
    setCatalogCache(new Map(CATALOG.map(e => [e.programme_id, e])))
    setProgrammesIndex(new Map(INDEX.map(e => [e.programme_id, e])))
  })
  afterAll(() => {
    setCatalogCache(new Map())
    setProgrammesIndex(new Map())
  })

  it('pins both legs\' ordered candidate lists over the fixture corpus', () => {
    const actual: Record<string, { tier1: Row[]; index: Row[] }> = {}
    for (const q of QUERIES) {
      actual[q] = { tier1: render(tier1Search(q)), index: render(programmesIndexSearch(q)) }
    }
    expect(actual).toEqual(EXPECTED)
  })
})
