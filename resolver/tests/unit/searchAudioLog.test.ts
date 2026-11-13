/**
 * The `'merged audio search'` log line's `relevance_gate` field — the
 * observability half of the relevance floor
 * (`.scratch/search-improvements/15-unknown-brand-resolved-200-once.md`).
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { Page } from 'playwright'

vi.mock('../../src/mergedSearch.js', () => ({
  mergedAudioSearch: vi.fn(),
}))

import { searchAudio } from '../../src/resolver/searchAudio.js'
import { mergedAudioSearch } from '../../src/mergedSearch.js'
import type { Candidate } from '../../src/resolver/vpidExtraction.js'

const mockPage = {} as Page

function merged(candidates: Candidate[]) {
  return {
    candidates,
    rankPathPre: 'merged' as const,
    tier1Count: 0,
    tier3Count: 21,
    programmesIndexCount: 0,
    tier3BrandsProbed: 10,
    tier3BrandsPromoted: 4,
    shortCircuitedTier3: false,
    chosenProgrammeId: null,
  }
}

function capture() {
  const lines: Record<string, unknown>[] = []
  return {
    lines,
    log: { info: (obj: Record<string, unknown>) => { lines.push(JSON.parse(JSON.stringify(obj))) } },
  }
}

beforeEach(() => { vi.clearAllMocks() })

describe('searchAudio — relevance_gate on the merged audio search line', () => {
  it('reports every zero-scoring promoted row as dropped', async () => {
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce(merged([
      { programme_id: 'b006qpgr', title: 'The Archers', href: '/sounds/brand/b006qpgr', source: 'tier1', score: 0 },
      { programme_id: 'b006qykl', title: 'Desert Island Discs', href: '/sounds/brand/b006qykl', source: 'tier1', score: 0 },
      { programme_id: 'b006qykl2', title: 'In Our Time', href: '/sounds/brand/b006qykl2', source: 'tier1', score: 0 },
      { programme_id: 'b006qshd', title: 'More or Less', href: '/sounds/brand/b006qshd', source: 'tier1', score: 0 },
    ]) as never)

    const { lines, log } = capture()
    await searchAudio(mockPage, 'nonexistent-brand-12345-xyzzy', log as never)

    expect(lines).toHaveLength(1)
    expect(lines[0]).toMatchObject({ relevance_gate: 'dropped:4 kept:0', query: 'nonexistent-brand-12345-xyzzy' })
  })

  it('reports a matching row as kept', async () => {
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce(merged([
      { programme_id: 'b006qykl', title: 'Desert Island Discs', href: '/sounds/brand/b006qykl', source: 'tier1', score: 1 },
    ]) as never)

    const { lines, log } = capture()
    await searchAudio(mockPage, 'desert island discs', log as never)

    expect(lines[0]).toMatchObject({ relevance_gate: 'dropped:0 kept:1' })
  })

  it('falls back to the canonical scorer when a row carries no score (defensive — unreachable from the real merge, which always sets score)', async () => {
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce(merged([
      { programme_id: 'b006qshd', title: 'More or Less', href: '/sounds/brand/b006qshd', source: 'tier1' },
      { programme_id: 'b006qpgr', title: 'The Archers', href: '/sounds/brand/b006qpgr', source: 'tier1' },
    ]) as never)

    const { lines, log } = capture()
    await searchAudio(mockPage, 'more or less', log as never)

    expect(lines[0]).toMatchObject({ relevance_gate: 'dropped:1 kept:1' })
  })
  it('counts a row sharing one token with a longer query (coverage below the floor) as dropped, matching the 404 the gate gives', async () => {
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce(merged([
      { programme_id: 'p000rb', title: 'Fame Under Fire: Russell Brand on Trial', href: '/sounds/brand/p000rb', source: 'tier1', score: 0.25 },
    ]) as never)

    const { lines, log } = capture()
    await searchAudio(mockPage, 'brand zqxv xyzzy', log as never)

    expect(lines[0]).toMatchObject({ relevance_gate: 'dropped:1 kept:0' })
  })
  it('counts only the floor-passing row as kept when the top symmetric scorer fails the coverage floor', async () => {
    vi.mocked(mergedAudioSearch).mockResolvedValueOnce(merged([
      { programme_id: 'p000aaaa', title: 'Alpha', href: '/sounds/brand/p000aaaa', source: 'tier1', score: 0.33 },
      { programme_id: 'p000bbbb', title: 'Alpha Bravo Delta Echo Foxtrot Golf Hotel', href: '/sounds/brand/p000bbbb', source: 'tier1', score: 0.29 },
    ]) as never)

    const { lines, log } = capture()
    await searchAudio(mockPage, 'alpha bravo charlie', log as never)

    expect(lines[0]).toMatchObject({ relevance_gate: 'dropped:1 kept:1' })
  })
})
