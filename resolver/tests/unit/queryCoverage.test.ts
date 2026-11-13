import { describe, it, expect } from 'vitest'
import { queryCoverage, MIN_QUERY_COVERAGE } from '../../src/resolver/candidatePick.js'

describe('queryCoverage', () => {
  it.each([
    ['archers omnibus', 'The Archers', 0.5],
    ['today', 'Farming Today', 1],
    ['brand zqxv xyzzy', 'Russell Brand on Trial', 1 / 3],
    ['', 'The Archers', 0],
    ['archers', '', 0],
  ])('%j vs %j = %d', (q, t, expected) => {
    expect(queryCoverage(q, t)).toBeCloseTo(expected)
  })

  it('floor is one half', () => {
    expect(MIN_QUERY_COVERAGE).toBe(0.5)
  })
})
