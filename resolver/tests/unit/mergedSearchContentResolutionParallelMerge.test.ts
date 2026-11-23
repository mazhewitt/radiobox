/**
 * content-resolution: the on-demand merged path runs Tier 1 (pre-warmed
 * catalog) and Tier 3 (ARIA browser search) concurrently, waits for both, and
 * merges them into one deduped, score-sorted candidate list; and a one-token
 * subset match ("today" vs "Farming Today") never reaches the auto-play band.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import type { Page } from 'playwright'

vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(async () => []),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

import { mergedAudioSearch, setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { scoreTitle } from '../../src/resolver/candidatePick.js'
import { searchCandidates } from '../../src/resolver/vpidExtraction.js'
import { phoneticEncode, type CatalogEntry } from '../../src/catalog/directory.js'

const mockPage = {} as Page
const HIGH_CONFIDENCE = 0.9

function makeEntry(pid: string, title: string): CatalogEntry {
  return {
    programme_id: pid,
    title,
    feed_url: `https://podcasts.files.bbci.co.uk/${pid}.rss`,
    network_id: 'radio4',
    last_publish_date: '',
    title_phonetic: phoneticEncode(title),
  }
}

type Tier3Hit = { programme_id: string; title: string; href: string }

function deferred<T>() {
  let resolve!: (v: T) => void
  const promise = new Promise<T>(r => { resolve = r })
  return { promise, resolve }
}

/** Let every already-queued promise continuation run (no wall clock). */
async function drainMicrotasks(): Promise<void> {
  for (let i = 0; i < 20; i++) await Promise.resolve()
}

let fetchStub: ReturnType<typeof vi.spyOn>

beforeEach(() => {
  vi.clearAllMocks()
  fetchStub = vi.spyOn(global, 'fetch').mockResolvedValue(new Response('', { status: 404 }))
  setProgrammesIndex(new Map())
  setCatalogCache(new Map())
  vi.mocked(searchCandidates).mockResolvedValue([])
})

describe('content-resolution — on-demand Tier 1 and Tier 3 run in parallel and merge', () => {
  // spec: content-resolution/on-demand-audio-runs-tier-1-and-tier-3-in-parallel-and-merges-candidates
  it('starts Tier 3 with Tier 1, waits for both legs, and merges one deduped score-sorted list', async () => {
    setCatalogCache(new Map([['b006qshd', makeEntry('b006qshd', 'More or Less')]]))
    const tier3 = deferred<Tier3Hit[]>()
    vi.mocked(searchCandidates).mockReturnValue(tier3.promise)

    let settled = false
    const pending = mergedAudioSearch(mockPage, 'more or less stats').then(r => { settled = true; return r })

    // Tier 3 (the ARIA browser search) was started at once, beside Tier 1.
    expect(searchCandidates).toHaveBeenCalledTimes(1)
    expect(searchCandidates).toHaveBeenCalledWith(mockPage, 'more or less stats')
    // …and the merge waits for it.
    await drainMicrotasks()
    expect(settled).toBe(false)

    tier3.resolve([
      // Same PID as a Tier 1 entry: the Tier 1 candidate must survive.
      { programme_id: 'b006qshd', title: 'More or Less (browser title)', href: '/sounds/play/b006qshd' },
      { programme_id: 'b00snr0w', title: 'More or Less: Behind the Stats', href: '/sounds/play/b00snr0w' },
      { programme_id: 'p0abc123', title: 'Stats Stories', href: '/sounds/play/p0abc123' },
    ])
    const result = await pending

    expect(result.rankPathPre).toBe('merged')
    expect(result.shortCircuitedTier3).toBe(false)
    expect(result.tier1Count).toBe(1)
    expect(result.tier3Count).toBe(3)

    // Deduped by programme_id.
    const ids = result.candidates.map(c => c.programme_id)
    expect(new Set(ids).size).toBe(ids.length)
    expect([...ids].sort()).toEqual(['b006qshd', 'b00snr0w', 'p0abc123'])

    // The Tier 1 entry wins the duplicate.
    const dup = result.candidates.find(c => c.programme_id === 'b006qshd')!
    expect(dup.title).toBe('More or Less')
    expect(dup.source).toBe('tier1')

    // Each candidate has { programme_id, title, href, score } plus its tier.
    for (const c of result.candidates) {
      expect(typeof c.programme_id).toBe('string')
      expect(typeof c.title).toBe('string')
      expect(typeof c.href).toBe('string')
      expect(c.score).toBe(scoreTitle('more or less stats', c.title))
      expect(['tier1', 'tier3']).toContain(c.source)
    }
    expect(result.candidates.find(c => c.programme_id === 'p0abc123')!.source).toBe('tier3')

    // Sorted by the canonical scorer, best first.
    const scores = result.candidates.map(c => c.score as number)
    expect(scores).toEqual([...scores].sort((a, b) => b - a))
    expect(scores[0]).toBeGreaterThan(scores[scores.length - 1])
  })

  // spec: content-resolution/on-demand-audio-runs-tier-1-and-tier-3-in-parallel-and-merges-candidates
  it('the Tier 1 leg answers from the pre-warmed catalog with no request-time RSS fetch', async () => {
    setCatalogCache(new Map([['b006qshd', makeEntry('b006qshd', 'More or Less')]]))
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'p0abc123', title: 'Less is More', href: '/sounds/play/p0abc123' },
    ])

    const result = await mergedAudioSearch(mockPage, 'more or less please')

    expect(result.rankPathPre).toBe('merged')
    expect(result.candidates.find(c => c.programme_id === 'b006qshd')?.source).toBe('tier1')
    // No name→PID lookup or feed GET: nothing touched the network at all.
    expect(fetchStub).not.toHaveBeenCalled()
  })

  // spec: content-resolution/on-demand-audio-runs-tier-1-and-tier-3-in-parallel-and-merges-candidates
  it('picks no winner with CSS selectors on the merged search path', () => {
    const read = (rel: string) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), 'utf8')
    const merged = read('../../src/mergedSearch.ts')
    const search = read('../../src/resolver/vpidExtraction.ts')
    const searchFn = search.slice(
      search.indexOf('export async function searchCandidates'),
      search.indexOf('export async function resolveOnDemand'),
    )
    expect(searchFn.length).toBeGreaterThan(0)
    for (const src of [merged, searchFn]) {
      expect(src).not.toMatch(/a\[href/)
      expect(src).not.toMatch(/href\*=/)
      expect(src).not.toMatch(/\$\$?\(/)
    }
    // The browser leg reads the accessibility tree.
    expect(searchFn).toMatch(/ariaSnapshot\(\)/)
  })
})

describe('content-resolution — subset match stays out of the auto-play band', () => {
  // spec: content-resolution/subset-match-stays-blocked-from-the-auto-play-band
  it('"today" vs "Farming Today" scores 0.5, below HIGH_CONFIDENCE, and is not short-circuited', async () => {
    expect(scoreTitle('today', 'Farming Today')).toBe(0.5)
    expect(scoreTitle('today', 'Farming Today')).toBeLessThan(HIGH_CONFIDENCE)

    setCatalogCache(new Map([['b006qj8q', makeEntry('b006qj8q', 'Farming Today')]]))

    const result = await mergedAudioSearch(mockPage, 'today')

    expect(result.rankPathPre).toBe('merged')
    expect(result.shortCircuitedTier3).toBe(false)
    expect(result.chosenProgrammeId).toBeFalsy()
    const farming = result.candidates.find(c => c.programme_id === 'b006qj8q')!
    expect(farming.score).toBe(0.5)
  })
})
