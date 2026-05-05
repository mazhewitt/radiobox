import { describe, it, expect } from 'vitest'

const RUN_LIVE = process.env.RADIOBOX_LIVE_INTEGRATION === '1'
const BASE_URL = process.env.RESOLVER_URL

if (RUN_LIVE && !BASE_URL) {
  throw new Error('RESOLVER_URL must be set when RADIOBOX_LIVE_INTEGRATION=1')
}

if (RUN_LIVE) {
  console.log(`Running live UK stream integration tests against: ${BASE_URL}`)
} else {
  console.log('Skipping live UK stream integration tests; set RADIOBOX_LIVE_INTEGRATION=1 and RESOLVER_URL to enable')
}

const describeLive = RUN_LIVE ? describe : describe.skip

async function resolve(name: string) {
  const res = await fetch(`${BASE_URL!}/resolve`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ kind: 'live_radio', name }),
  })
  const body = await res.json()
  return { status: res.status, body }
}

describeLive('live-radio UK Akamai stream URL', () => {
  it('resolves bbc_radio_one to a UK Akamai HLS URL', async () => {
    const { status, body } = await resolve('radio1')
    expect(status).toBe(200)
    expect(body.tier).toBe('tier2')
    expect(body.stream_url).toMatch(/\/hls\/uk\/.+\/aks\/bbc_radio_one\.m3u8$/)
  }, 30_000)

  it('resolves bbc_radio_five_live to a UK Akamai HLS URL', async () => {
    const { status, body } = await resolve('radio5live')
    expect(status).toBe(200)
    expect(body.tier).toBe('tier2')
    expect(body.stream_url).toMatch(/\/hls\/uk\/.+\/aks\/bbc_radio_five_live\.m3u8$/)
  }, 30_000)
})
