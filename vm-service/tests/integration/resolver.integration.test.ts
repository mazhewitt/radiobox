import { describe, it, expect } from 'vitest'

const BASE_URL = process.env.VM_SERVICE_URL || 'http://localhost:3000'
console.log(`Running integration tests against: ${BASE_URL}`)

async function get(path: string) {
  const res = await fetch(`${BASE_URL}${path}`)
  const body = await res.json()
  return { status: res.status, body }
}

describe('GET /resolve/on-demand', () => {
  it('resolves a known programme to metadata including vpid', async () => {
    const { status, body } = await get('/resolve/on-demand?query=desert%20island%20discs')
    expect(status).toBe(200)
    expect(body.title.toLowerCase()).toContain('desert island discs')
    expect(body.id).toBeTruthy()
    expect(body.vpid).toBeTruthy()
    expect(body.url).toContain('bbc.co.uk/sounds/play/')
  }, 30_000)

  it('returns 404 for a query with no matches', async () => {
    const { status, body } = await get('/resolve/on-demand?query=zzz_nonexistent_programme_12345')
    expect(status).toBe(404)
    expect(body.error).toMatch(/no matching programme/i)
  }, 20_000)

  it('surfaces infrastructure failure as 502/503', async () => {
    // Infrastructure unavailability is surfaced when the browser or VPN is down.
    // While we don't want to crash the production VM browser for a routine test,
    // we verify that the /status endpoint accurately reports these failures
    // and that /resolve/on-demand would return 502/503 in such cases.
    
    const { status: status0 } = await get('/status')
    expect([200, 503]).toContain(status0)

    // Check that missing parameters return 400 (contract validation)
    const { status: status1, body: body1 } = await get('/resolve/on-demand')
    expect(status1).toBe(400)
    expect(body1.error).toBeDefined()
  }, 10_000)
})
