/**
 * The `'merged audio search'` log line, driven end to end through the REAL
 * `searchAudio` → `mergedAudioSearch` pair. Only the browser search
 * (`searchCandidates`) and the RSS probe's `fetch` are stubbed, so the counts
 * on the line are the ones the merge actually computed.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import type { Page } from 'playwright'

vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(async () => []),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

import { searchAudio } from '../../src/resolver/searchAudio.js'
import { setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { searchCandidates } from '../../src/resolver/vpidExtraction.js'
import { phoneticEncode, type CatalogEntry } from '../../src/catalog/directory.js'
import type { ProgrammesIndexEntry } from '../../src/catalog/programmesIndex.js'

const mockPage = {} as Page

function catalogEntry(pid: string, title: string): CatalogEntry {
  return {
    programme_id: pid,
    title,
    feed_url: `https://podcasts.files.bbci.co.uk/${pid}.rss`,
    network_id: 'radio4',
    last_publish_date: '',
    title_phonetic: phoneticEncode(title),
  }
}

function indexEntry(pid: string, title: string): ProgrammesIndexEntry {
  return {
    programme_id: pid,
    title,
    kind: 'brand',
    network_id: 'radio4',
    first_broadcast_date: '',
    title_phonetic: phoneticEncode(title),
  }
}

function capture() {
  const lines: { obj: Record<string, unknown>; msg: unknown }[] = []
  return {
    lines,
    log: {
      info: (obj: Record<string, unknown>, msg?: unknown) => { lines.push({ obj: JSON.parse(JSON.stringify(obj)), msg }) },
      warn: () => {},
    },
  }
}

function mergedLines(lines: { obj: Record<string, unknown>; msg: unknown }[]) {
  return lines.filter(l => l.msg === 'merged audio search').map(l => l.obj)
}

beforeEach(() => {
  vi.clearAllMocks()
  vi.spyOn(global, 'fetch').mockResolvedValue(new Response('', { status: 404 }))
  vi.mocked(searchCandidates).mockResolvedValue([])
  setCatalogCache(new Map())
  setProgrammesIndex(new Map())
})

afterEach(() => {
  vi.restoreAllMocks()
  setCatalogCache(new Map())
  setProgrammesIndex(new Map())
})

describe('merged audio search log line — content-resolution observability', () => {
  // spec: content-resolution/short-circuit-log-line-on-a-curated-catalog-hit
  // spec: content-resolution/programmes-index-contributions-are-counted-separately
  it('a curated-catalog short-circuit emits one line with rank_path_pre catalog_short_circuit, tier1_count, short_circuited_tier3 true, the chosen programme_id and programmes_index_count 0', async () => {
    setCatalogCache(new Map([['b006qykl', catalogEntry('b006qykl', 'In Our Time')]]))
    // An index entry with the same title: the index must neither trigger nor be counted on this path.
    setProgrammesIndex(new Map([['b006zzzz', indexEntry('b006zzzz', 'In Our Time')]]))

    const { lines, log } = capture()
    await searchAudio(mockPage, 'in our time', log as never)

    const merged = mergedLines(lines)
    expect(merged).toHaveLength(1)
    expect(merged[0]).toMatchObject({
      rank_path_pre: 'catalog_short_circuit',
      tier1_count: 1,
      short_circuited_tier3: true,
      chosen_programme_id: 'b006qykl',
      programmes_index_count: 0,
    })
  })

  // spec: content-resolution/merged-path-log-line-when-the-catalog-does-not-win-outright
  it('a merged path run to completion emits one line with rank_path_pre merged, tier1_count, tier3_count, merged_count and short_circuited_tier3 false', async () => {
    // "Farming Today" scores below HIGH_CONFIDENCE for "today", so no short-circuit.
    setCatalogCache(new Map([['b006qj8q', catalogEntry('b006qj8q', 'Farming Today')]]))
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b0000aaa', title: 'Today', href: '/sounds/play/b0000aaa' },
      { programme_id: 'b0000bbb', title: 'Today in Parliament', href: '/sounds/play/b0000bbb' },
    ])

    const { lines, log } = capture()
    await searchAudio(mockPage, 'today', log as never)

    const merged = mergedLines(lines)
    expect(merged).toHaveLength(1)
    expect(merged[0]).toMatchObject({
      rank_path_pre: 'merged',
      tier1_count: 1,
      tier3_count: 2,
      merged_count: 3,
      short_circuited_tier3: false,
    })
  })

  // spec: content-resolution/programmes-index-contributions-are-counted-separately
  it('programmes-index candidates on the merged path are reported in programmes_index_count and leave tier1_count unchanged', async () => {
    setCatalogCache(new Map([['b006qj8q', catalogEntry('b006qj8q', 'Farming Today')]]))
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b0000aaa', title: 'Today in Parliament', href: '/sounds/play/b0000aaa' },
    ])

    const without = capture()
    await searchAudio(mockPage, 'the today programme', without.log as never)

    setProgrammesIndex(new Map([['b006qj9z', indexEntry('b006qj9z', 'Today')]]))
    const withIndex = capture()
    const result = await searchAudio(mockPage, 'the today programme', withIndex.log as never)

    // The index candidate really is among the emitted candidates.
    expect(result.candidates.map(c => c.programme_id)).toContain('b006qj9z')

    const before = mergedLines(without.lines)
    const after = mergedLines(withIndex.lines)
    expect(before).toHaveLength(1)
    expect(after).toHaveLength(1)
    expect(before[0]).toMatchObject({ rank_path_pre: 'merged', programmes_index_count: 0, tier1_count: 1, tier3_count: 1 })
    expect(after[0]).toMatchObject({ rank_path_pre: 'merged', programmes_index_count: 1, tier3_count: 1 })
    expect(after[0].tier1_count).toBe(before[0].tier1_count)
  })
})
