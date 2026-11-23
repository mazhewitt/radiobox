/**
 * podcasts: a phonetic candidate's emitted score is capped.
 *
 * One test drives every clause of the scenario through the real merged path
 * (real scoreTitle, real phoneticEncode): the capped number, the capped order,
 * the MIN_PLAUSIBLE floor, and the below-cap case left unchanged.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { Page } from 'playwright'

vi.mock('../../src/resolver/vpidExtraction.js', () => ({
  searchCandidates: vi.fn(async () => []),
  ResolveNotFoundError: class ResolveNotFoundError extends Error {},
}))

import { mergedAudioSearch, setCatalogCache, setProgrammesIndex } from '../../src/mergedSearch.js'
import { scoreTitle, PHONETIC_SCORE_CAP } from '../../src/resolver/candidatePick.js'
import { searchCandidates } from '../../src/resolver/vpidExtraction.js'
import { phoneticEncode, type CatalogEntry } from '../../src/catalog/directory.js'

const mockPage = {} as Page

// The orchestrator's shipped MIN_PLAUSIBLE default (RankingConfig in
// crates/radiobox-orchestrator/src/ranking.rs); it lives in another service, so
// it is pinned here as a value.
const ORCHESTRATOR_MIN_PLAUSIBLE = 0.4

function makeEntry(pid: string, title: string, lastPublishDate = ''): CatalogEntry {
  return {
    programme_id: pid,
    title,
    feed_url: `https://podcasts.files.bbci.co.uk/${pid}.rss`,
    network_id: 'radio4',
    last_publish_date: lastPublishDate,
    title_phonetic: phoneticEncode(title),
  }
}

const byId = (cands: readonly { programme_id: string }[], pid: string) =>
  cands.find(c => c.programme_id === pid)!

describe('podcasts — a phonetic candidate\'s emitted score is capped', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    // No real RSS HEAD probes: every brand probe reads "no feed".
    vi.spyOn(global, 'fetch').mockResolvedValue(new Response('', { status: 404 }))
    vi.mocked(searchCandidates).mockResolvedValue([])
    setCatalogCache(new Map())
    setProgrammesIndex(new Map())
  })

  // spec: podcasts/a-phonetic-candidate-s-emitted-score-is-capped
  it('caps the emitted score and merged order, stays plausible, and leaves a below-cap score unchanged', async () => {
    // WHEN: a phonetic candidate whose raw token score is above the cap.
    setCatalogCache(new Map([
      // Token-best and fresher, so the phonetic pass looks past it.
      ['b000aaaa', makeEntry('b000aaaa', 'Sunday Worship Extra', '2026-07-02T09:00:00+0100')],
      // Sound-alike of the query, raw token score 2/3 (above the cap).
      ['b000bbbb', makeEntry('b000bbbb', 'Sunday Worship Servis', '2026-07-01T09:00:00+0100')],
    ]))
    // A genuine token match scoring between the cap and the sound-alike's raw score.
    vi.mocked(searchCandidates).mockResolvedValue([
      { programme_id: 'b000cccc', title: 'Sunday Worship Service Live Home', href: '/sounds/brand/b000cccc' },
    ])
    const query = 'sunday worship service'
    const rawPhonetic = scoreTitle(query, 'Sunday Worship Servis')
    const between = scoreTitle(query, 'Sunday Worship Service Live Home')
    expect(rawPhonetic).toBeGreaterThan(PHONETIC_SCORE_CAP)
    expect(between).toBeGreaterThan(PHONETIC_SCORE_CAP)
    expect(between).toBeLessThan(rawPhonetic)

    const capped = await mergedAudioSearch(mockPage, query)

    const phon = byId(capped.candidates, 'b000bbbb')
    expect(phon.phonetic).toBe(true)
    // THEN: the emitted score is the cap, not the raw score.
    expect(phon.score).toBe(PHONETIC_SCORE_CAP)
    // AND: the cap governs merged ordering.
    const ids = capped.candidates.map(c => c.programme_id)
    expect(ids).toContain('b000cccc')
    expect(ids.indexOf('b000cccc')).toBeLessThan(ids.indexOf('b000bbbb'))
    // AND: still at or above MIN_PLAUSIBLE, so it can be offered for confirmation.
    expect(phon.score).toBeGreaterThanOrEqual(ORCHESTRATOR_MIN_PLAUSIBLE)

    // WHEN: the phonetic candidate's raw token score is already below the cap.
    vi.mocked(searchCandidates).mockResolvedValue([])
    setCatalogCache(new Map([
      ['p02nrss1', makeEntry('p02nrss1', 'More or Less')],
      ['b006qk11', makeEntry('b006qk11', 'Less Ordinary')],
    ]))

    const low = await mergedAudioSearch(mockPage, 'moral less')

    const lowPhon = byId(low.candidates, 'p02nrss1')
    expect(lowPhon.phonetic).toBe(true)
    const rawLow = scoreTitle('moral less', 'More or Less')
    expect(rawLow).toBeLessThan(PHONETIC_SCORE_CAP)
    // THEN: its own lower score is emitted unchanged.
    expect(lowPhon.score).toBe(rawLow)
  })
})
