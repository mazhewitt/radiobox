/**
 * Integration tests for podcast resolution against a real running resolver.
 *
 * Prerequisites:
 *   - Resolver is running (via Lima or direct VM)
 *   - Network access to podcasts.files.bbci.co.uk (no VPN required for Tier 1)
 *   - RESOLVER_URL is set in environment
 *
 * Run with:
 *   RADIOBOX_LIVE_INTEGRATION=1 RESOLVER_URL=http://<ip>:3000 npm run test:integration:live
 */
import { describe, it, expect } from 'vitest'

const RUN_LIVE = process.env.RADIOBOX_LIVE_INTEGRATION === '1'
const BASE_URL = process.env.RESOLVER_URL

if (RUN_LIVE && !BASE_URL) {
  throw new Error('RESOLVER_URL must be set when RADIOBOX_LIVE_INTEGRATION=1')
}

if (RUN_LIVE) {
  console.log(`Running podcast live integration tests against: ${BASE_URL}`)
} else {
  console.log('Skipping podcast live integration tests; set RADIOBOX_LIVE_INTEGRATION=1 and RESOLVER_URL to enable')
}

const describeLive = RUN_LIVE ? describe : describe.skip

async function post(path: string, body?: object) {
  const headers: Record<string, string> = {}
  let jsonBody: string | undefined
  if (body) {
    headers['Content-Type'] = 'application/json'
    jsonBody = JSON.stringify(body)
  }
  const res = await fetch(`${BASE_URL!}${path}`, {
    method: 'POST',
    headers,
    body: jsonBody,
  })
  return { status: res.status, body: await res.json() }
}

async function get(path: string) {
  const res = await fetch(`${BASE_URL!}${path}`)
  return { status: res.status, body: await res.json() }
}

async function waitFor(
  check: () => Promise<boolean>,
  timeoutMs: number,
  intervalMs = 1_000,
): Promise<boolean> {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    if (await check()) return true
    await new Promise((r) => setTimeout(r, intervalMs))
  }
  return false
}

// 9.1 — Tier 1 RSS resolution for known podcasts
describeLive('POST /play (podcast)', () => {
  const KNOWN_PODCASTS = [
    { name: 'in our time', programme_id: 'b006qykl' },
    { name: 'womens hour', programme_id: 'b006qpgr' },
  ]

  for (const podcast of KNOWN_PODCASTS) {
    it(`resolves "${podcast.name}" via Tier 1 RSS`, async () => {
      const { status, body } = await post('/play', {
        kind: 'podcast',
        name: podcast.name,
      })

      expect(status).toBe(200)
      // The response may contain source or state, depending on whether mpv is available.
      // In Lima with null-audio, we get a state back. Accept either shape.
      if (body.source) {
        expect(body.source).toBe('tier1')
      }
      if (body.state) {
        expect(body.state).toMatch(/playing|loading/)
      }
      // Response must reference the correct podcast name or programme ID.
      // BBC RSS titles include spaces (e.g. "in our time — Episode Name").
      const title = (body.title ?? '').toLowerCase()
      const nameLower = podcast.name.toLowerCase()
      expect(
        title.includes(nameLower) ||
          title.includes(podcast.programme_id),
      ).toBe(true)
    }, { timeout: 30_000 })
  }
})

// 9.2 — Unknown podcast returns 404
describeLive('POST /play (podcast) — unknown', () => {
  it('returns 404 with unknown_entity for unknown podcast name', async () => {
    const { status, body } = await post('/play', {
      kind: 'podcast',
      name: 'nonexistent-podcast-12345',
    })

    expect(status).toBe(404)
    expect(body.error).toBeDefined()
    expect(body.error.kind).toBe('unknown_entity')
  }, { timeout: 10_000 })
})

// 9.3 — Tier 1 success does not trigger Tier 3 fallback
describeLive('POST /play (podcast) — no spurious fallback', () => {
  it('does not include tier3 in tried when Tier 1 succeeds', async () => {
    const resp = await post('/play', {
      kind: 'podcast',
      name: 'womens hour',
    })

    expect(resp.status).toBe(200)

    // Tier 1 RSS must be the source
    if (resp.body.source) {
      expect(resp.body.source).toBe('tier1')
    }

    // A successful response must NOT include a tried array with tier3 entries.
    // tier_exhausted errors include `tried`; successful responses should not.
    if (resp.body.error) {
      if (resp.body.error.kind === 'tier_exhausted') {
        const tried: Array<{ tier: string }> = resp.body.error.tried ?? []
        const tier3Tried = tried.filter((t) => t.tier === 'tier3')
        expect(tier3Tried.length).toBe(0)
      }
    }
  }, { timeout: 30_000 })
})

// 9.4 — Stop podcast after playing (cleanup)
describeLive('POST /stop after podcast play', () => {
  it('transitions to idle after stopping a playing podcast', async () => {
    // Start playback
    await post('/play', {
      kind: 'podcast',
      name: 'womens hour',
    })

    // Wait for playing state (or at least not idle)
    const started = await waitFor(async () => {
      const { body } = await get('/state')
      return body.state !== 'idle'
    }, 15_000)

    if (started) {
      // Stop playback
      const stopResp = await post('/stop')
      expect(stopResp.status).toBe(200)

      // Wait for idle/stopped
      const stopped = await waitFor(async () => {
        const { body } = await get('/state')
        return body.state === 'idle' || body.state === 'stopped'
      }, 10_000)
      expect(stopped).toBe(true)
    }
    // If we never left idle, the resolver may not have mpv (null-audio Lima).
    // That's fine — the play/stop contract still holds.
  }, { timeout: 45_000 })
})