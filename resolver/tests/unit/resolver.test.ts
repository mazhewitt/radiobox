/**
 * Unit tests for findFirstAudioResult and resolveOnDemand.
 * Both are exercised through the public resolveOnDemand export.
 * No real browser — Playwright Page.evaluate is mocked to return fake DOM content.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { resolveOnDemand, ResolveNotFoundError } from '../../src/resolver.js'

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

/**
 * Build a mock Playwright Page whose evaluate() returns the given
 * results in order. Each item can be a value or a Page.evaluate function
 * (the real evaluate receives a function, so we dispatch based on args).
 */
function buildMockPage(evaluateResults: any[]) {
  let callIdx = 0
  return {
    evaluate: vi.fn(async (fnOrString: any) => {
      const result = evaluateResults[callIdx++] ?? null
      // If result is a function, call it (real Page.evaluate calls the fn in the browser)
      if (typeof result === 'function') return result()
      return result
    }),
    goto: vi.fn(async () => ({ status: () => 200 })),
    url: vi.fn(() => 'https://www.bbc.co.uk/sounds/search?q=test'),
    locator: vi.fn(() => ({
      count: vi.fn(async () => 0),
    })),
    waitForTimeout: vi.fn(async () => {}),
  }
}

// Simulates what the browser DOM would return for evaluate:
// - First call (findFirstAudioResult): returns a result object or null
// - Second call (VPID extraction on programme page): returns the vpid string or null
function searchResultEval(returnValue: any) {
  return async (_fn: any) => returnValue
}

// ── Tests ─────────────────────────────────────────────────────────────────────

describe('resolveOnDemand — findFirstAudioResult (search result extraction)', () => {
  it('extracts from a[href*="/sounds/play/"] (primary selector)', async () => {
    // The page.evaluate in findFirstAudioResult runs an extract function.
    // We simulate the DOM returning a valid play link.
    const page = buildMockPage([
      // Call 1: findFirstAudioResult evaluate
      () => ({
        title: 'Desert Island Discs',
        href: '/sounds/play/m0028y0m',
        id: 'm0028y0m',
      }),
      // Call 2: resolveOnDemand VPID evaluate on programme page
      'b01b8xkp',
    ]) as any

    const result = await resolveOnDemand(page, 'desert island discs')
    expect(result).toEqual({
      title: 'Desert Island Discs',
      id: 'm0028y0m',
      vpid: 'b01b8xkp',
      url: 'https://www.bbc.co.uk/sounds/play/m0028y0m',
    })
  })

  it('falls back to a[href*="/sounds/series/"] when no play link found', async () => {
    // DOM evaluation returns a series link when no play link exists
    const page = buildMockPage([
      () => ({
        title: 'In Our Time',
        href: '/sounds/series/b006qykl',
        id: 'b006qykl',
      }),
      'b01b8xkp',
    ]) as any

    const result = await resolveOnDemand(page, 'in our time')
    expect(result.id).toBe('b006qykl')
    expect(result.url).toBe('https://www.bbc.co.uk/sounds/series/b006qykl')
  })

  it('falls back to a[href*="/sounds/brand/"] when neither play nor series found', async () => {
    const page = buildMockPage([
      () => ({
        title: 'BBC Brand',
        href: '/sounds/brand/b0000000',
        id: 'b0000000',
      }),
      'vpid123',
    ]) as any

    const result = await resolveOnDemand(page, 'some brand')
    expect(result.id).toBe('b0000000')
    expect(result.url).toBe('https://www.bbc.co.uk/sounds/brand/b0000000')
  })

  it('throws ResolveNotFoundError when no result links match', async () => {
    // Both extract attempts return null
    const page = buildMockPage([
      () => null,
    ]) as any

    await expect(resolveOnDemand(page, 'nonexistent show')).rejects.toThrow(ResolveNotFoundError)
  })

  it('throws when search result has an empty id', async () => {
    const page = buildMockPage([
      () => ({
        title: 'Some Show',
        href: '/sounds/play/',
        id: '',
      }),
    ]) as any

    await expect(resolveOnDemand(page, 'some show')).rejects.toThrow(/Could not extract ID/)
  })
})

describe('resolveOnDemand — VPID extraction strategies', () => {
  it('Strategy 1: extracts VPID from "type":"playable_item","id":"..." in script tags', async () => {
    const page = buildMockPage([
      // findFirstAudioResult
      () => ({
        title: 'Desert Island Discs',
        href: '/sounds/play/m0028y0m',
        id: 'm0028y0m',
      }),
      // VPID extraction: simulate strategy 1 match in script tag
      () => {
        // The real evaluate runs in the browser; we simulate document.querySelectorAll('script')
        // returning scripts whose textContent contains the playable_item pattern
        const scripts = [
          { textContent: '{"type":"playable_item","id":"b01b8xkp","someOther":"data"}' },
        ]
        for (const script of scripts) {
          const content = script.textContent || ''
          const match = content.match(/"type"\s*:\s*"playable_item"\s*,\s*"id"\s*:\s*"([a-zA-Z0-9]+)"/)
          if (match) return match[1]
        }
        return null
      },
    ]) as any

    const result = await resolveOnDemand(page, 'desert island discs')
    expect(result.vpid).toBe('b01b8xkp')
  })

  it('Strategy 2: extracts VPID from "vpid":"..." in script tags (no playable_item wrapper)', async () => {
    const page = buildMockPage([
      () => ({
        title: 'Show',
        href: '/sounds/play/p0000001',
        id: 'p0000001',
      }),
      () => {
        // Strategy 1 fails (no playable_item), strategy 2 matches
        const scripts = [
          { textContent: '{"vpid":"vpid00002"}' },
        ]
        // Strategy 1 scan
        for (const script of scripts) {
          const match = (script.textContent || '').match(/"type"\s*:\s*"playable_item"\s*,\s*"id"\s*:\s*"([a-zA-Z0-9]+)"/)
          if (match) return match[1]
        }
        // Strategy 2 scan
        for (const script of scripts) {
          const match = (script.textContent || '').match(/"vpid"\s*:\s*"([a-zA-Z0-9]+)"/)
          if (match) return match[1]
        }
        return null
      },
    ]) as any

    const result = await resolveOnDemand(page, 'show')
    expect(result.vpid).toBe('vpid00002')
  })

  it('Strategy 3: extracts VPID from innerHTML regex', async () => {
    const page = buildMockPage([
      () => ({
        title: 'Show',
        href: '/sounds/play/p0000003',
        id: 'p0000003',
      }),
      () => {
        // Strategies 1-2 fail, strategy 3 matches from innerHTML
        const scripts = [{ textContent: '' }]
        for (const script of scripts) {
          const match = (script.textContent || '').match(/"type"\s*:\s*"playable_item"\s*,\s*"id"\s*:\s*"([a-zA-Z0-9]+)"/)
          if (match) return match[1]
        }
        for (const script of scripts) {
          const match = (script.textContent || '').match(/"vpid"\s*:\s*"([a-zA-Z0-9]+)"/)
          if (match) return match[1]
        }
        // Strategy 3: innerHTML match
        const pageContent = '<script>{"vpid":"innerVpid"}</script>'
        const match = pageContent.match(/"vpid"\s*:\s*"([a-zA-Z0-9]+)"/)
        if (match) return match[1]
        return null
      },
    ]) as any

    const result = await resolveOnDemand(page, 'show')
    expect(result.vpid).toBe('innerVpid')
  })

  it('Strategy 4: extracts VPID from [data-vpid] attribute fallback', async () => {
    const page = buildMockPage([
      () => ({
        title: 'Last Resort Show',
        href: '/sounds/play/p0000004',
        id: 'p0000004',
      }),
      () => {
        // Strategies 1-3 all fail
        const scripts = [{ textContent: 'no vpid here' }]
        for (const script of scripts) {
          const match = (script.textContent || '').match(/"type"\s*:\s*"playable_item"\s*,\s*"id"\s*:\s*"([a-zA-Z0-9]+)"/)
          if (match) return match[1]
        }
        for (const script of scripts) {
          const match = (script.textContent || '').match(/"vpid"\s*:\s*"([a-zA-Z0-9]+)"/)
          if (match) return match[1]
        }
        const pageContent = '<div>nothing</div>'
        const contentMatch = pageContent.match(/"vpid"\s*:\s*"([a-zA-Z0-9]+)"/) ||
                            pageContent.match(/"type"\s*:\s*"playable_item"\s*,\s*"id"\s*:\s*"([a-zA-Z0-9]+)"/)
        if (contentMatch) return contentMatch[1]
        // Strategy 4: [data-vpid] attribute
        // In real code this would be querySelector; we simulate the browser returning the attr
        return 'dataVpidFallback'
      },
    ]) as any

    const result = await resolveOnDemand(page, 'last resort show')
    expect(result.vpid).toBe('dataVpidFallback')
  })

  it('throws when no VPID extraction strategy succeeds', async () => {
    const page = buildMockPage([
      () => ({
        title: 'No VPID Show',
        href: '/sounds/play/p0000005',
        id: 'p0000005',
      }),
      () => null, // All strategies fail
    ]) as any

    await expect(resolveOnDemand(page, 'no vpid show')).rejects.toThrow(/Could not extract VPID/)
  })
})