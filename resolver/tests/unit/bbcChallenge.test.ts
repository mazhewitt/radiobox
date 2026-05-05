import { describe, it, expect } from 'vitest'
import { looksLikeBbcChallenge, ariaSnapshotContainsChallenge } from '../../src/bbcChallenge.js'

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

describe('ariaSnapshotContainsChallenge', () => {
  it('detects the challenge heading in an aria snapshot', () => {
    const snapshot = '- main:\n  - heading "error 404 - oops, the page you\'re looking for is no longer here" [level=2]'
    expect(ariaSnapshotContainsChallenge(snapshot)).toBe(true)
  })

  it('detects the challenge heading when h2 is outside main', () => {
    // This is the bug: the old CSS selector h1, main h1, main h2 would miss this
    const snapshot = '- heading "error 404 - oops, the page you\'re looking for is no longer here" [level=2]\n- main:\n  - heading "try searching for it instead" [level=1]'
    expect(ariaSnapshotContainsChallenge(snapshot)).toBe(true)
  })

  it('rejects a normal BBC Sounds page aria snapshot', () => {
    const snapshot = '- main:\n  - heading "BBC Radio 4" [level=1]\n  - button "Play"'
    expect(ariaSnapshotContainsChallenge(snapshot)).toBe(false)
  })

  it('rejects empty/null/undefined snapshots', () => {
    expect(ariaSnapshotContainsChallenge('')).toBe(false)
    expect(ariaSnapshotContainsChallenge(null as any)).toBe(false)
    expect(ariaSnapshotContainsChallenge(undefined as any)).toBe(false)
  })
})
