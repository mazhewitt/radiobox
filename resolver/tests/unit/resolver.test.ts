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

// ── parseSearchCandidates — episode-aware titles ──────────────────────────────
// The bug: BBC Sounds labels every episode card with the BRAND ("Politically"),
// so an episode-specific query ("Ten Years After Brexit 1. The Economy") had zero
// tokens to match and was refused. The episode-distinguishing text lives in the
// card's child `paragraph` nodes — these tests pin that it now reaches the title.

describe('parseSearchCandidates — episode-aware titles', () => {
  // spec: content-resolution/episode-results-carry-episode-aware-titles
  it('composes brand + season + episode for a /sounds/play/ card (Ten Years After Brexit)', () => {
    const snapshot = fixtureYaml('search-ten-years-after-brexit.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const ep = candidates.find(c => c.programme_id === 'm002xjkx')
    expect(ep).toBeDefined()
    expect(ep!.href).toBe('/sounds/play/m002xjkx')
    // Pin the exact composed shape: brand — season — episode, with the description
    // and date·duration excluded.
    expect(ep!.title).toBe('Politically — Ten Years After Brexit — 1. The Economy')
  })

  it('keeps the brand-only title for the /sounds/brand/ card', () => {
    const snapshot = fixtureYaml('search-ten-years-after-brexit.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const brand = candidates.find(c => c.programme_id === 'm002y10k')
    expect(brand).toBeDefined()
    expect(brand!.href).toBe('/sounds/brand/m002y10k')
    expect(brand!.title).toBe('Politically')
  })

  it('distinguishes sibling episodes of the same brand by their episode title', () => {
    const snapshot = fixtureYaml('search-ten-years-after-brexit.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const economy = candidates.find(c => c.programme_id === 'm002xjkx')
    const union = candidates.find(c => c.programme_id === 'm002xjr4')
    expect(economy!.title).toContain('1. The Economy')
    expect(union!.title).toContain('2. The Union')
    expect(economy!.title).not.toEqual(union!.title)
  })

  it('does not let the "More episodes" affordance pollute an episode title', () => {
    const snapshot = fixtureYaml('search-ten-years-after-brexit.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const ep = candidates.find(c => c.programme_id === 'm002xjkx')
    expect(ep!.title).not.toMatch(/more episodes/i)
    // "More episodes of Politically" is its own brand candidate (deduped once),
    // carrying its accessible-name title, not merged into the episode.
    const more = candidates.find(c => c.programme_id === 'm00249zx')
    expect(more).toBeDefined()
    expect(more!.title).toBe('More episodes of Politically')
  })

  it('handles a single-episode card with no season line (real Desert Island Discs episode)', () => {
    // b01b8yy0: brand "Desert Island Discs" + one episode paragraph
    // ("Sir David Attenborough") + description + date·duration. No "season" line.
    const snapshot = fixtureYaml('search-desert-island-discs.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const ep = candidates.find(c => c.programme_id === 'b01b8yy0')
    expect(ep).toBeDefined()
    expect(ep!.title).toContain('Desert Island Discs')
    expect(ep!.title).toContain('Sir David Attenborough')
    // description / date·duration excluded
    expect(ep!.title).not.toMatch(/interviewed by Kirsty Young/i)
    expect(ep!.title).not.toMatch(/42 mins/i)
  })

  it('keeps real /sounds/brand/ titles unchanged (no regression for brand cards)', () => {
    const snapshot = fixtureYaml('search-desert-island-discs.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const brand = candidates.find(c => c.programme_id === 'b006qnmr')
    expect(brand!.href).toBe('/sounds/brand/b006qnmr')
    expect(brand!.title).toBe('Desert Island Discs')
  })

  it('falls back to the accessible-name title when a play/series link exposes no child paragraphs (DOM-drift safety)', () => {
    // Inline form (older Playwright / DOM drift): no child paragraph nodes.
    const snapshot = `- link "In Our Time" [href="/sounds/series/b006qykl"]`
    const candidates = parseSearchCandidates(snapshot)
    expect(candidates).toHaveLength(1)
    expect(candidates[0].title).toBe('In Our Time')
  })

  it('does not silently drop a card whose accessible name contains escaped quotes', () => {
    // p0bhqs2r's name is YAML single-quote wrapped AND contains \"…\" — the old
    // [^"]* capture truncated at the first inner quote and dropped the card.
    const snapshot = fixtureYaml('search-desert-island-discs.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const ep = candidates.find(c => c.programme_id === 'p0bhqs2r')
    expect(ep).toBeDefined()
    expect(ep!.href).toBe('/sounds/play/p0bhqs2r')
    expect(ep!.title).toContain('Latest News Picks')
  })

  it('un-doubles apostrophes from a YAML single-quote-wrapped name', () => {
    // Gardeners'' Question Time (doubled '' in the wrapped YAML scalar) must
    // become a single apostrophe so a user query token-matches it.
    const snapshot = fixtureYaml('search-the-archers.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const gqt = candidates.find(c => c.programme_id === 'm0014qdg')
    expect(gqt).toBeDefined()
    expect(gqt!.title).toContain("Gardeners' Question Time")
    expect(gqt!.title).not.toContain("''")
  })

  it('falls back to brand-only for a card whose only non-date paragraph is the description', () => {
    // m002p0ds / m000qxd4: [description, date] only — no season/episode line. The
    // description must NOT leak into the title; brand-only is the clean result.
    const snapshot = fixtureYaml('search-the-archers.yaml')
    const candidates = parseSearchCandidates(snapshot)
    const truthLies = candidates.find(c => c.programme_id === 'm002p0ds')
    expect(truthLies!.title).toBe('The Archers: Truth and Lies')
    expect(truthLies!.title).not.toMatch(/Claire Skinner/i)
    const social = candidates.find(c => c.programme_id === 'm000qxd4')
    expect(social!.title).toBe('A Social History of The Archers')
    expect(social!.title).not.toMatch(/Kynaston/i)
  })

  it('does not treat a "minimum"/"minister" title paragraph as a date·duration line', () => {
    // \bmins?\b must not match "minimum". A date-prefixed episode title about the
    // minimum wage must keep its episode paragraph, not revert to brand-only.
    const snapshot = `- listitem:
  - 'link "PM, 26 Feb 2026 The minimum wage debate, A look at low-pay policy., release date: 26 Feb 2026, duration: 30 mins"':
    - /url: /sounds/play/m00minwg
    - text: PM
    - paragraph: 26 Feb 2026 The minimum wage debate
    - paragraph: A look at low-pay policy.
    - paragraph: 26 Feb 2026 , 30 mins`
    const candidates = parseSearchCandidates(snapshot)
    const ep = candidates.find(c => c.programme_id === 'm00minwg')
    expect(ep).toBeDefined()
    expect(ep!.title).toContain('minimum wage')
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
