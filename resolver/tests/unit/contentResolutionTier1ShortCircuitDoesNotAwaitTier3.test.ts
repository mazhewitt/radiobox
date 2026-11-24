/**
 * content-resolution: a deterministic-clear Tier 1 hit (exactly one cached
 * candidate scoring at or above HIGH_CONFIDENCE, a raw PID counting as 1.0)
 * returns that candidate without waiting for Tier 3, logs the short-circuit,
 * and the still-running Tier 3 leg cannot hold the response.
 *
 * Drives the real `searchAudio` → real `mergedAudioSearch`; only the Tier 3
 * browser search is stubbed, as a promise that NEVER settles.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import type { Page } from 'playwright'

vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

import { searchAudio } from '../../src/resolver/searchAudio.js'
import { setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { searchCandidates } from '../../src/resolver/vpidExtraction.js'
import { phoneticEncode, type CatalogEntry } from '../../src/catalog/directory.js'

const mockPage = {} as Page

function entry(pid: string, title: string): CatalogEntry {
  return {
    programme_id: pid,
    title,
    feed_url: `https://podcasts.files.bbci.co.uk/${pid}.rss`,
    network_id: 'radio4',
    last_publish_date: '',
    title_phonetic: phoneticEncode(title),
  }
}

function capture() {
  const lines: Record<string, unknown>[] = []
  return {
    lines,
    log: {
      info: (obj: Record<string, unknown>) => { lines.push(JSON.parse(JSON.stringify(obj))) },
      warn: () => {},
    },
  }
}

beforeEach(() => {
  vi.clearAllMocks()
  // Tier 3 never settles: a response that waited for it would never arrive.
  vi.mocked(searchCandidates).mockImplementation(() => new Promise(() => {}))
  // Any network probe would mean the merged (non-short-circuit) path ran.
  vi.spyOn(global, 'fetch').mockRejectedValue(new Error('no network in this test'))
  setProgrammesIndex(new Map())
  setCatalogCache(new Map([
    ['b006qykl', entry('b006qykl', 'In Our Time')],
    ['b006qshd', entry('b006qshd', 'More or Less')],
  ]))
})

afterEach(() => {
  vi.restoreAllMocks()
})

const SHORT_CIRCUIT_CASES = [
  { label: 'exact title', query: 'in our time' },
  { label: 'raw programme ID', query: 'b006qykl' },
]

describe('content-resolution — deterministic-clear Tier 1 hit short-circuits Tier 3', () => {
  for (const c of SHORT_CIRCUIT_CASES) {
    // spec: content-resolution/deterministic-clear-tier-1-hit-short-circuits-tier-3
    it(`a single HIGH_CONFIDENCE Tier 1 hit returns without awaiting a hung Tier 3 and logs the short-circuit (${c.label})`, async () => {
      const { lines, log } = capture()

      const result = await searchAudio(mockPage, c.query, log as never)

      // Tier 3 was started (parallel legs) but is still pending, so the
      // response provably did not wait on it.
      expect(vi.mocked(searchCandidates)).toHaveBeenCalledOnce()
      expect(result.candidates).toHaveLength(1)
      expect(result.candidates[0]).toMatchObject({ programme_id: 'b006qykl', title: 'In Our Time', source: 'tier1', score: 1 })
      expect(result.rankPathPre).toBe('catalog_short_circuit')
      expect(result.shortCircuitedTier3).toBe(true)

      const line = lines.find(l => 'rank_path_pre' in l)
      expect(line).toMatchObject({
        rank_path_pre: 'catalog_short_circuit',
        short_circuited_tier3: true,
        chosen_programme_id: 'b006qykl',
      })
    })
  }
})
