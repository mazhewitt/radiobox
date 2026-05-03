import { describe, it, expect } from 'vitest'
import { looksLikeBbcChallenge } from '../../src/bbcChallenge.js'

describe('looksLikeBbcChallenge', () => {
  it('matches the canonical anti-scrape heading', () => {
    expect(looksLikeBbcChallenge('error 404 - oops, the page you\'re looking for is no longer here')).toBe(true)
  })

  it('matches the partial heading even if BBC drops the leading "error 404"', () => {
    expect(looksLikeBbcChallenge('Page you\'re looking for is no longer here')).toBe(true)
  })

  it('is case-insensitive', () => {
    expect(looksLikeBbcChallenge('ERROR 404 - OOPS')).toBe(true)
  })

  it('rejects unrelated headings', () => {
    expect(looksLikeBbcChallenge('Radio 4 - Listen Live - BBC Sounds')).toBe(false)
    expect(looksLikeBbcChallenge('Search results for "desert island discs"')).toBe(false)
  })

  it('rejects empty/null/undefined input', () => {
    expect(looksLikeBbcChallenge('')).toBe(false)
    expect(looksLikeBbcChallenge(null)).toBe(false)
    expect(looksLikeBbcChallenge(undefined)).toBe(false)
  })
})
