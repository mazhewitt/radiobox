/**
 * Unit tests for parseSearchCandidates, searchCandidates, and resolveOnDemand.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { parseSearchCandidates, searchCandidates, resolveOnDemand } from '../../src/resolver/vpidExtraction.js'

// ── Mocks ─────────────────────────────────────────────────────────────────────

vi.mock('../../src/navigation.js', () => ({
  gotoDomContentLoaded: vi.fn(async () => ({ status: () => 200 })),
}))

vi.mock('../../src/auth.js', () => ({
  handleLoginRedirect: vi.fn(async () => false),
}))

beforeEach(() => {
  vi.clearAllMocks()
})

// ── Helpers ───────────────────────────────────────────────────────────────────

function fixtureYaml(name: string): string {
  return readFileSync(
    join(__dirname, 'fixtures', name),
    'utf8',
  )
}

function buildMockPage(snapshot: string, evaluateResults: any[] = []) {
  let evalIdx = 0
  const locatorMock = () => ({
    count: vi.fn(async () => 1),
    first: () => ({
      ariaSnapshot: vi.fn(async () => snapshot),
    }),
  })
  return {
    evaluate: vi.fn(async () => {
      const result = evaluateResults[evalIdx++] ?? null
      if (typeof result === 'function') return result()
      return result
    }),
    goto: vi.fn(async () => ({ status: () => 200 })),
    url: vi.fn(() => 'https://www.bbc.co.uk/sounds/search?q=test'),
    locator: vi.fn(() => locatorMock()),
    waitForTimeout: vi.fn(async () => {}),
  }
}

// ── parseSearchCandidates ─────────────────────────────────────────────────────

describe('parseSearchCandidates — fixture-based candidate extraction', () => {
  it('extracts PM candidates from fixture', () => {
    const snapshot = fixtureYaml('search-PM.yaml')
    const candidates = parseSearchCandidates(snapshot)
    expect(candidates.length).toBeGreaterThanOrEqual(1)
    const pm = candidates.find(c => c.title === 'PM')
    expect(pm).toBeDefined()
    expect(pm!.programme_id).toBe('b006qskw')
    expect(pm!.href).toBe('/sounds/brand/b006qskw')
  })

  it('extracts food programme candidates from fixture', () => {
    const snapshot = fixtureYaml('search-food-programme.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const foodProg = candidates.find(c => c.title === 'The Food Programme')
    expect(foodProg).toBeDefined()
    expect(foodProg!.programme_id).toBe('b006qnx3')
  })

  it('extracts today candidates from fixture', () => {
    const snapshot = fixtureYaml('search-today.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const today = candidates.find(c => c.title === 'Today')
    expect(today).toBeDefined()
    expect(today!.programme_id).toBe('b006qj9z')
  })

  it('drops live-station hrefs from today fixture (Tier 2 territory, not on-demand)', () => {
    const snapshot = fixtureYaml('search-today.yaml')
    const candidates = parseSearchCandidates(snapshot)
    expect(candidates.every(c => !c.href.includes('/sounds/play/live/'))).toBe(true)
  })

  it('extracts the archers candidates from fixture', () => {
    const snapshot = fixtureYaml('search-the-archers.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const archers = candidates.find(c => c.title === 'The Archers')
    expect(archers).toBeDefined()
    expect(archers!.programme_id).toBe('b006qpgr')
  })

  it('extracts desert island discs candidates from fixture', () => {
    const snapshot = fixtureYaml('search-desert-island-discs.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const did = candidates.find(c => c.title === 'Desert Island Discs')
    expect(did).toBeDefined()
    expect(did!.programme_id).toBe('b006qnmr')
  })

  it('extracts the food chain (the bug that motivated this fix) from food programme fixture', () => {
    const snapshot = fixtureYaml('search-food-programme.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const foodChain = candidates.find(c => c.title === 'The Food Chain')
    expect(foodChain).toBeDefined()
    expect(foodChain!.programme_id).toBe('p028z2z0')
  })

  it('returns empty array when no audio links in snapshot', () => {
    const snapshot = '- text: No results found'
    expect(parseSearchCandidates(snapshot)).toEqual([])
  })

  it('drops non-audio hrefs', () => {
    const snapshot = `- link "Homepage" [href="/"]
- link "News" [href="/news"]
- link "Desert Island Discs" [href="/sounds/series/b006qnmr"]`
    const candidates = parseSearchCandidates(snapshot)
    expect(candidates).toHaveLength(1)
    expect(candidates[0].title).toBe('Desert Island Discs')
  })

  it('handles /sounds/play/, /sounds/series/, and /sounds/brand/ hrefs', () => {
    const snapshot = `- link "Episode" [href="/sounds/play/m001xxxx"]
- link "Series" [href="/sounds/series/b000yyyy"]
- link "Brand" [href="/sounds/brand/p000zzzz"]`
    const candidates = parseSearchCandidates(snapshot)
    expect(candidates).toHaveLength(3)
    expect(candidates[0].programme_id).toBe('m001xxxx')
    expect(candidates[1].programme_id).toBe('b000yyyy')
    expect(candidates[2].programme_id).toBe('p000zzzz')
  })
})

// ── searchCandidates ──────────────────────────────────────────────────────────

describe('searchCandidates — navigation + snapshot + parse', () => {
  it('returns parsed candidates from the page snapshot', async () => {
    const snapshot = `- link "In Our Time" [href="/sounds/series/b006qykl"]`
    const page = buildMockPage(snapshot) as any

    const candidates = await searchCandidates(page, 'in our time')
    expect(candidates).toHaveLength(1)
    expect(candidates[0].title).toBe('In Our Time')
    expect(candidates[0].programme_id).toBe('b006qykl')
  })

  it('returns empty array when results region has no audio links', async () => {
    const page = buildMockPage('- text: No results') as any
    const candidates = await searchCandidates(page, 'zzznoresults')
    expect(candidates).toEqual([])
  })
})

// ── resolveOnDemand ───────────────────────────────────────────────────────────

describe('resolveOnDemand — VPID extraction from chosen candidate', () => {
  const candidate = {
    programme_id: 'm0028y0m',
    title: 'Desert Island Discs',
    href: '/sounds/play/m0028y0m',
  }

  it('extracts VPID via Strategy 1 (playable_item pattern)', async () => {
    const page = buildMockPage('', [
      () => {
        const scripts = [{ textContent: '{"type":"playable_item","id":"b01b8xkp"}' }]
        for (const s of scripts) {
          const m = s.textContent.match(/"type"\s*:\s*"playable_item"\s*,\s*"id"\s*:\s*"([a-zA-Z0-9]+)"/)
          if (m) return m[1]
        }
        return null
      },
    ]) as any

    const result = await resolveOnDemand(page, candidate)
    expect(result).toEqual({
      title: 'Desert Island Discs',
      id: 'm0028y0m',
      vpid: 'b01b8xkp',
      url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
    })
  })

  it('extracts VPID via Strategy 2 (vpid field)', async () => {
    const page = buildMockPage('', [
      () => {
        const scripts = [{ textContent: '{"vpid":"vpid00002"}' }]
        for (const s of scripts) {
          const m = s.textContent.match(/"type"\s*:\s*"playable_item"\s*,\s*"id"\s*:\s*"([a-zA-Z0-9]+)"/)
          if (m) return m[1]
        }
        for (const s of scripts) {
          const m = s.textContent.match(/"vpid"\s*:\s*"([a-zA-Z0-9]+)"/)
          if (m) return m[1]
        }
        return null
      },
    ]) as any

    const result = await resolveOnDemand(page, candidate)
    expect(result.vpid).toBe('vpid00002')
  })

  it('extracts VPID via data-vpid attribute fallback', async () => {
    const page = buildMockPage('', [() => 'dataVpid']) as any
    const result = await resolveOnDemand(page, candidate)
    expect(result.vpid).toBe('dataVpid')
  })

  it('throws when no VPID extraction strategy succeeds', async () => {
    const page = buildMockPage('', [() => null]) as any
    await expect(resolveOnDemand(page, candidate)).rejects.toThrow(/Could not extract VPID/)
  })

  it('returns correct url derived from candidate href for series links', async () => {
    const seriesCandidate = {
      programme_id: 'b006qykl',
      title: 'In Our Time',
      href: '/sounds/series/b006qykl',
    }
    const page = buildMockPage('', [() => 'somevpid']) as any
    const result = await resolveOnDemand(page, seriesCandidate)
    expect(result.url).toBe('https://www.bbc.co.uk/sounds/series/b006qykl')
    expect(result.id).toBe('b006qykl')
  })
})
