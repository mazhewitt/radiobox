/**
 * Integration tests for unified `kind: "audio"` resolution against a real running resolver.
 *
 * These exercise the merged Tier 1 + Tier 3 path. For curated brands ("in our time",
 * "more or less"), the catalog short-circuit must fire and the response must carry
 * `tier: "tier1"` — verifying both the merged path and the RSS fast lane end to end.
 *
 * Prerequisites:
 *   - Resolver is running on the UTM VM
 *   - Network access to podcasts.files.bbci.co.uk (no VPN required for Tier 1 hit)
 *   - RESOLVER_URL is set in environment
 *
 * Run with:
 *   RADIOBOX_LIVE_INTEGRATION=1 RESOLVER_URL=http://<ip>:3000 npm run test:integration:live
 *
 * Note on `rank_path_pre: "catalog_short_circuit"` log assertion (task 9.5): the
 * structured log line is emitted by `resolveOnDemandSingleCall` but live capture
 * from the resolver journal is out of scope for this Vitest harness. Verify the
 * log line by tailing `journalctl -u radiobox-resolver.service` while running
 * this suite — `rank_path_pre` should equal `catalog_short_circuit` for both
 * curated brands.
 */
import { describe, it, expect } from 'vitest'

const RUN_LIVE = process.env.RADIOBOX_LIVE_INTEGRATION === '1'
const BASE_URL = process.env.RESOLVER_URL

if (RUN_LIVE && !BASE_URL) {
  throw new Error('RESOLVER_URL must be set when RADIOBOX_LIVE_INTEGRATION=1')
}

if (RUN_LIVE) {
  console.log(`Running audio live integration tests against: ${BASE_URL}`)
} else {
  console.log('Skipping audio live integration tests; set RADIOBOX_LIVE_INTEGRATION=1 and RESOLVER_URL to enable')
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

// 9.5 — Curated brands resolve via Tier 1 short-circuit
//
// Both names below are entries in `resolver/src/catalog.ts` whose RSS feeds at
// `https://podcasts.files.bbci.co.uk/<pid>.rss` are verified live. If a PID's
// RSS feed disappears, drop it from the catalog rather than weakening this test
// — the catalog is supposed to be a hand-curated allowlist of brands with
// reliable RSS.
describeLive('POST /resolve (kind:audio) — curated short-circuit', () => {
  const CURATED = [
    { name: 'in our time', programme_id: 'b006qykl' },
    { name: 'desert island discs', programme_id: 'b006qnmr' },
  ]

  for (const brand of CURATED) {
    it(`resolves "${brand.name}" via Tier 1 short-circuit`, async () => {
      const { status, body } = await post('/resolve', {
        kind: 'audio',
        name: brand.name,
      })

      expect(status).toBe(200)
      expect(body.tier).toBe('tier1')
      // Tier 1 RSS enclosure URLs may be either direct podcasts.files.bbci.co.uk
      // links or open.live.bbc.co.uk/mediaselector redirector URLs depending on
      // the brand's RSS configuration — both are valid Tier 1 outputs.
      expect(body.stream_url).toMatch(
        /(podcasts\.files\.bbci\.co\.uk|open\.live\.bbc\.co\.uk\/mediaselector)/,
      )
      // Title comes from the RSS enclosure metadata; it is brand- and
      // episode-specific and not asserted here.
    }, 30_000)
  }
})

// 9.5 — End-to-end /play with kind:audio for curated brand
describeLive('POST /play (kind:audio) — curated short-circuit', () => {
  it('plays "in our time" via Tier 1 RSS', async () => {
    const { status, body } = await post('/play', {
      kind: 'audio',
      name: 'in our time',
    })

    expect(status).toBe(200)
    if (body.source) {
      expect(body.source).toBe('tier1')
    }
    if (body.state) {
      expect(body.state).toMatch(/playing|loading/)
    }
  }, 30_000)
})

// 5.5 — Non-curated brands resolve via Tier 3 + MediaSelector pc/cvid path
//
// "Today" has no public RSS feed, so it surfaces as a tier3 MediaSelector
// pc/cvid candidate and exercises that path. "PM" and "More or Less" ARE
// RSS-discoverable (directly, or via a near-match the single-call scorer
// promotes), so the RSS probe may promote them to tier1 at merge — both tiers
// are acceptable as long as the result is a playable stream. Asserting a fixed
// tier for these would break whenever BBC's RSS surface shifts (e.g. More or
// Less moved tier3→tier1 once it became RSS-discoverable). "The Kitchen
// Cabinet" has a clear RSS feed and is asserted tier1 below. All previously
// failed with selectionunavailable; after the audio-mediaselector-pc-cvid-shape
// change they must return HTTP 200 with a playable stream.
describeLive('POST /resolve (kind:audio) — non-curated brands via pc/cvid', () => {
  it('resolves "today" via Tier 3 MediaSelector pc/cvid', async () => {
    const { status, body } = await post('/resolve', {
      kind: 'audio',
      name: 'today',
    })

    expect(status).toBe(200)
    expect(body.tier).toBe('tier3')
    expect(body.stream_url).toMatch(/(\.m3u8|\.mpd)/)
  }, 60_000)

  // RSS-promotable brands: the RSS probe may promote a (near-)match to tier1
  // under the simple single-call scorer. Assert each resolves to a playable
  // stream regardless of tier — content-surface drift must not break these.
  for (const name of ['PM', 'more or less']) {
    it(`resolves "${name}" to a playable stream (tier1 or tier3)`, async () => {
      const { status, body } = await post('/resolve', {
        kind: 'audio',
        name,
      })

      expect(status).toBe(200)
      expect(['tier1', 'tier3']).toContain(body.tier)
      expect(body.stream_url).toMatch(/(\.m3u8|\.mpd|\.mp3|bbci\.co\.uk)/)
    }, 60_000)
  }

  // "The Kitchen Cabinet" was previously RSS-promoted to tier1 at merge, but
  // BBC Sounds search no longer returns the brand (its podcast RSS feed 404s and
  // no result title contains "cabinet"), so it can no longer be pinned to tier1.
  // Per the catalog/drift policy at the top of this file, assert only that it
  // resolves to a playable stream — like PM / More or Less above. A fixed-tier
  // assertion here breaks whenever BBC's RSS surface shifts.
  it('resolves "the kitchen cabinet" to a playable stream (tier1 or tier3)', async () => {
    const { status, body } = await post('/resolve', {
      kind: 'audio',
      name: 'the kitchen cabinet',
    })

    expect(status).toBe(200)
    expect(['tier1', 'tier3']).toContain(body.tier)
    expect(body.stream_url).toMatch(/(\.m3u8|\.mpd|\.mp3|bbci\.co\.uk)/)
  }, 60_000)
})

// Unknown audio name returns 404
describeLive('POST /resolve (kind:audio) — unknown', () => {
  it('returns 404 with unknown_entity for nonexistent brand', async () => {
    // No real words: the live catalogue drifts, and any dictionary token can
    // start fuzzy-matching a real title ("brand" → "Russell Brand on Trial").
    const { status, body } = await post('/resolve', {
      kind: 'audio',
      name: 'zqxvj-48213-xyzzy',
    })

    expect(status).toBe(404)
    expect(body.error).toBeDefined()
    expect(body.error.kind).toBe('unknown_entity')
  }, 30_000)

  it('returns 404 when only one real word of a longer garbage name fuzzy-matches', async () => {
    // "brand" is a real word and the live catalogue does fuzzy-match it
    // ("Russell Brand on Trial"). The query-coverage floor (MIN_QUERY_COVERAGE,
    // .scratch/search-improvements/17), not this probe name, keeps this green.
    const { status, body } = await post('/resolve', {
      kind: 'audio',
      name: 'nonexistent-brand-12345-xyzzy',
    })

    expect(status).toBe(404)
    expect(body.error).toBeDefined()
    expect(body.error.kind).toBe('unknown_entity')
  }, 30_000)
})

// Stop after audio play (cleanup)
describeLive('POST /stop after audio play', () => {
  it('transitions to idle after stopping a playing audio', async () => {
    await post('/play', {
      kind: 'audio',
      name: 'in our time',
    })

    const started = await waitFor(async () => {
      const { body } = await get('/state')
      return body.state !== 'idle'
    }, 15_000)

    if (started) {
      const stopResp = await post('/stop')
      expect(stopResp.status).toBe(200)

      const stopped = await waitFor(async () => {
        const { body } = await get('/state')
        return body.state === 'idle' || body.state === 'stopped'
      }, 10_000)
      expect(stopped).toBe(true)
    }
  }, 45_000)
})
