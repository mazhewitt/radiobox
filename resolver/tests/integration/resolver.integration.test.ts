import { describe, it, expect } from 'vitest'

const RUN_LIVE = process.env.RADIOBOX_LIVE_INTEGRATION === '1'
const SKIP_BBC_BROWSER = process.env.RADIOBOX_SKIP_BBC_BROWSER_TESTS === '1'
const BASE_URL = process.env.RESOLVER_URL

if (RUN_LIVE && !BASE_URL) {
  throw new Error('RESOLVER_URL must be set when RADIOBOX_LIVE_INTEGRATION=1')
}

if (RUN_LIVE && SKIP_BBC_BROWSER) {
  console.log('Skipping resolver Tier 3 browser tests (RADIOBOX_SKIP_BBC_BROWSER_TESTS=1); these are validated on UTM, not Lima')
} else if (RUN_LIVE) {
  console.log(`Running live resolver integration tests against: ${BASE_URL}`)
} else {
  console.log('Skipping live resolver integration tests; set RADIOBOX_LIVE_INTEGRATION=1 and RESOLVER_URL to enable')
}

const describeLive = (RUN_LIVE && !SKIP_BBC_BROWSER) ? describe : describe.skip

async function get(path: string) {
  const res = await fetch(`${BASE_URL!}${path}`)
  const body = await res.json()
  return { status: res.status, body }
}

describeLive('GET /resolve/on-demand', () => {
  it('resolves a known programme to metadata including vpid', async () => {
    const { status, body } = await get('/resolve/on-demand?query=desert%20island%20discs')
    expect(status).toBe(200)
    expect(body.title.toLowerCase()).toContain('desert island discs')
    expect(body.id).toBeTruthy()
    expect(body.vpid).toBeTruthy()
    expect(body.url).toContain('/sounds/')
  }, 30_000)

  it('returns 404 for a query with no matches', async () => {
    const { status, body } = await get('/resolve/on-demand?query=zzz_nonexistent_programme_12345')
    expect(status).toBe(404)
    expect(body.error).toMatch(/no matching programme/i)
  }, 20_000)
})
