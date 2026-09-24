import { withSpan } from '../span.js'
import { resolveLiveRadio as resolveLiveRadioTier2, resolveOnDemand as resolveOnDemandTier2, type LiveFeed } from '../tiers/tier2MediaSelector.js'
import { resolvePodcast as resolveTier1Rss } from '../tiers/tier1Rss.js'
import { resolveOnDemand as resolveOnDemandCandidate, type Candidate } from './vpidExtraction.js'
import { resolveBrandEpisodeVpid } from './brandEpisode.js'
import { BRAND_HREF_RE } from '../soundsHref.js'
import { ResolverError, type Resolved, type TriedTier } from '../types.js'
import { pickBestCandidate } from './candidatePick.js'
import { searchAudio, relevanceScore } from './searchAudio.js'
import type { ResolverDeps } from './index.js'
import type { LiveFeedDecision } from '../liveFeedDecision.js'

async function ensureVpnReady(deps: ResolverDeps): Promise<void> {
  const vpn = await deps.getVpnReadiness()
  if (!vpn.connected || vpn.detected_country !== 'GB') {
    throw new ResolverError('vpn_unavailable', 503, 'Resolver VPN is not connected to a UK endpoint')
  }
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

function ensureBrowserReady(deps: ResolverDeps): void {
  const browser = deps.getBrowserStatus()
  if (browser.state !== 'ready') {
    throw new ResolverError(
      'browser_unavailable',
      503,
      browser.lastError ?? `Browser unavailable (state=${browser.state})`,
    )
  }
}

export async function resolveLiveRadio(
  deps: ResolverDeps,
  name: string,
  tried: TriedTier[],
  forceFeed?: 'ww',
): Promise<Resolved> {
  const stationId = deps.resolveStationId(name)
  if (!stationId) {
    throw new ResolverError('unknown_entity', 404, `Unknown station '${name}'`)
  }

  await withSpan('resolver.tier1', { outcome: 'skip', skip_reason: 'live_radio' }, async () => {})

  // A non-UK exit no longer fails the turn. Live radio degrades to BBC's
  // international (WW) feed, which serves without a UK IP — so a geo-block
  // costs the listener rights-restricted substitutions during some slots
  // rather than all BBC audio. See .scratch/bbc-vpn-uk-exit-blocked/03.
  //
  // `degraded` on the span is the only machine-readable trace that this
  // happened: per decision 2 the box stays silent about it on a successful
  // turn, so this attribute is what an operator alert has to key off.
  //
  // A transient readiness timeout with a recent good GB answer keeps UK
  // (`feed_basis: timeout_recent_gb`); `forceFeed: 'ww'` is /play's one-shot
  // fallback after such a UK play failed. See .scratch/bbc-live-stall-recovery/03.
  const decision: LiveFeedDecision = forceFeed === 'ww'
    ? { feed: 'ww', degraded: true, basis: 'uk_play_failed' }
    : await deps.getLiveFeedDecision()
  const ukEligible = decision.feed === 'uk'
  const feed: LiveFeed = decision.feed

  const tier2Attrs: Record<string, unknown> = { outcome: 'miss', feed, degraded: decision.degraded, feed_basis: decision.basis }
  let result: Resolved | undefined

  try {
    result = await withSpan('resolver.tier2', tier2Attrs, async () => {
      // The BBC session cookie is only meaningful to the UK path; the WW
      // manifest is served anonymously and the cookie fetch is a needless
      // round trip when we already know the exit is not UK-eligible.
      //
      // A UK choice on the timeout rule skips MediaSelector (and so the cookie)
      // and takes the deterministic UK URL: no network call over the tunnel
      // that just timed out, and nothing that can fail before /play's WW
      // fallback gets its chance.
      if (decision.basis === 'timeout_recent_gb') {
        const resolved = await resolveLiveRadioTier2(stationId, name, undefined, feed, { skipMediaSelector: true })
        tier2Attrs.outcome = 'win'
        return resolved
      }
      const cookieHeader = ukEligible ? await deps.getCookieHeader('https://www.bbc.co.uk') : undefined
      const resolved = await resolveLiveRadioTier2(stationId, name, cookieHeader, feed)
      tier2Attrs.outcome = 'win'
      return resolved
    })
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, errorMessage(error))
    tried.push({ tier: 'tier2', reason: mapped.message })
  }

  await withSpan('resolver.tier3', { outcome: 'skip', skip_reason: 'live_radio_no_tier3' }, async () => {})

  if (result) return { ...result, live_feed_basis: decision.basis }
  throw new ResolverError(
    'tier_exhausted',
    422,
    `All live-radio tiers failed for '${name}' — tier3 via browser requires MediaSelector and is not directly available from the resolver cascade`,
    tried,
  )
}

export async function resolveAudioBySearch(
  deps: ResolverDeps,
  name: string,
  tried: TriedTier[],
): Promise<Resolved> {
  // The gates run before any tier is attempted, but the content-resolution
  // spec wants one tier1 + one tier2 + one tier3 span for every cascade entry
  // regardless of which endpoint initiated it. Without these skips a search
  // turn that hits a dead browser or a non-UK exit is invisible to the tier
  // spans entirely. The original error is rethrown untouched so the HTTP
  // kind/status/message stay byte-identical.
  try {
    await ensureVpnReady(deps)
    ensureBrowserReady(deps)
  } catch (error) {
    if (error instanceof ResolverError && (error.kind === 'vpn_unavailable' || error.kind === 'browser_unavailable')) {
      const attrs = { outcome: 'skip', skip_reason: error.kind }
      await withSpan('resolver.tier1', { ...attrs }, async () => {})
      await withSpan('resolver.tier2', { ...attrs }, async () => {})
      await withSpan('resolver.tier3', { ...attrs }, async () => {})
    }
    throw error
  }

  const page = await deps.getPage()
  const result = await searchAudio(page, name, deps.log)
  const chosen = pickBestCandidate(name, result.candidates)
  // The relevance floor. `pickBestCandidate` starts at -1, so it returns the
  // top of the list even when that candidate shares NO token with the query —
  // which is how a nonsense query got a playable 200 from a fuzzy Sounds
  // search (.scratch/search-improvements/15-unknown-brand-resolved-200-once).
  // Requiring at least one shared non-stop token turns that into the same 404
  // the empty-candidate case already returns.
  //
  // This gates only the LEGACY auto-play path (`/resolve` and `/play` with
  // {kind:"audio", name}). A phonetic-only candidate with NO token overlap
  // emits score 0 and is refused here too (content-resolution: a sound-alike
  // goes to the ranker or to explicit confirmation, never auto-play); a
  // sound-alike that does share a token is not caught by this floor. The
  // candidate-list path (`/resolve/candidates` via `Resolver.searchAudio`) is
  // deliberately NOT gated — the orchestrator's ranker decides there.
  //
  // The refusal still emits the tier1/tier2/tier3 triad the spec requires for
  // every cascade entry: tier1 was searched and missed, tier2/tier3 are
  // skipped because there is nothing worth resolving.
  if (!chosen || relevanceScore(name, chosen) <= 0) {
    const reason = chosen ? 'no_relevant_candidate' : 'no_candidates'
    await withSpan('resolver.tier1', { outcome: 'miss', miss_reason: reason }, async () => {})
    await withSpan('resolver.tier2', { outcome: 'skip', skip_reason: reason }, async () => {})
    await withSpan('resolver.tier3', { outcome: 'skip', skip_reason: reason }, async () => {})
    throw new ResolverError('unknown_entity', 404, `No matching programme found for query: ${name}`)
  }

  return await resolveAudioByCandidate(deps, chosen, tried)
}

export async function resolveAudioByCandidate(
  deps: ResolverDeps,
  candidate: Candidate,
  tried: TriedTier[],
  episodePid?: string,
): Promise<Resolved> {
  if (candidate.source === 'tier1') {
    const tier1Attrs: Record<string, unknown> = { outcome: 'miss' }
    let result: Resolved | undefined
    try {
      result = await withSpan('resolver.tier1', tier1Attrs, async () => {
        try {
          const resolved = await resolveTier1Rss(candidate.programme_id, candidate.title, episodePid)
          tier1Attrs.outcome = 'win'
          return resolved
        } catch (error) {
          // Classify INSIDE the callback. `withSpan` emits from its own
          // `finally`, which runs as the throw propagates out of it — i.e.
          // strictly before the `catch` below. Setting the attribute there
          // would be too late for a real logger, which serialises at
          // `log.info()` time, even though an in-memory span sink holding
          // `attrs` by reference would still show it.
          tier1Attrs.miss_reason = error instanceof ResolverError ? (error.reason ?? 'unknown') : 'unknown'
          throw error
        }
      })
    } catch (error) {
      const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, errorMessage(error))
      tried.push({ tier: 'tier1', reason: mapped.message })
      await withSpan('resolver.tier2', { outcome: 'skip', skip_reason: 'tier1_path' }, async () => {})
      await withSpan('resolver.tier3', { outcome: 'skip', skip_reason: 'tier1_path' }, async () => {})
      // A definitive miss (an `episode_pid` the feed does not carry) is not a
      // tier failure: the spec's "Unknown pid is a typed miss" wants the 404
      // unknown_entity to reach the caller unchanged, and the content-resolution
      // rule is that definitive not-found never collapses into tier_exhausted.
      if (mapped.kind === 'unknown_entity') throw mapped
      throw new ResolverError('tier_exhausted', 422, `Tier 1 RSS resolution failed for '${candidate.title}'`, tried)
    }
    await withSpan('resolver.tier2', { outcome: 'skip', skip_reason: 'tier1_path' }, async () => {})
    await withSpan('resolver.tier3', { outcome: 'skip', skip_reason: 'tier1_path' }, async () => {})
    return result!
  }

  // Play-by-pid is a Tier 1 (RSS) affordance only: Tier 3 resolves a brand to
  // whatever episode the Sounds page currently points at and has no feed to
  // select from. An `episode_pid` here is ignored rather than failed — the
  // caller still gets the programme, which is the better of the two outcomes.
  if (episodePid) {
    deps.log.info({ programme_id: candidate.programme_id, episode_pid: episodePid }, 'episode_pid ignored on tier3 candidate')
  }

  await withSpan('resolver.tier1', { outcome: 'skip', skip_reason: 'tier3_candidate' }, async () => {})
  await ensureVpnReady(deps)

  // A brand href is a catalogue node, not a playable address — resolve it to
  // its current episode's vpid via the Programmes JSON API first, since that
  // works without a browser at all. Only fall through to the browser-based
  // extractor (which needs a ready browser + page) when the candidate isn't a
  // brand href, or the JSON lookup misses.
  const brandMatch = candidate.href.match(BRAND_HREF_RE)

  const tier3Attrs: Record<string, unknown> = { outcome: 'miss' }
  let metadata: { vpid: string; title: string; id: string; episodePid?: string }

  // ONE span covers VPID acquisition however it is obtained. Both routes must
  // sit inside the callback: `withSpan` times what the callback does, so
  // awaiting the JSON lookup outside it would report dur_ms ≈ 0 for the JSON
  // path and hide its cost — including the worst case, where both Programmes
  // requests time out before the browser fallback even starts. And they cannot
  // be two separate spans, because a JSON miss followed by a browser win is a
  // single cascade entry and would emit `resolver.tier3` twice, breaking the
  // "exactly one span per tier per cascade entry" requirement.
  try {
    metadata = await withSpan('resolver.tier3', tier3Attrs, async () => {
      if (brandMatch) {
        const brand = await resolveBrandEpisodeVpid(brandMatch[1])
        if (brand) {
          tier3Attrs.outcome = 'win'
          tier3Attrs.vpid_source = 'programmes_json'
          return { vpid: brand.vpid, title: brand.title, id: candidate.programme_id, episodePid: brand.episodePid }
        }
        // Record that the cheap route was tried and missed, so the JSON path's
        // hit rate is derivable from the spans alone.
        tier3Attrs.brand_json = 'miss'
      }
      ensureBrowserReady(deps)
      const page = await deps.getPage()
      const m = await resolveOnDemandCandidate(page, candidate)
      tier3Attrs.outcome = 'win'
      tier3Attrs.vpid_source = 'browser'
      return m
    })
  } catch (error) {
    // Browser readiness is a service-availability answer, not a tier outcome:
    // it must keep surfacing as 503 `browser_unavailable` exactly as it did
    // before this branch existed, rather than being folded into the
    // tier_exhausted mapping below.
    if (error instanceof ResolverError && error.kind === 'browser_unavailable') {
      // Tier 2 never ran, but the cascade entry still owes a span for it so the
      // archive can tell "browser down" from "tier2 unreached for some other
      // reason". Skip vocabulary only — this is not a tier outcome.
      await withSpan('resolver.tier2', { outcome: 'skip', skip_reason: 'browser_unavailable' }, async () => {})
      throw error
    }
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, errorMessage(error))
    tried.push({ tier: 'tier3', reason: mapped.message })
    await withSpan('resolver.tier2', { outcome: 'skip', skip_reason: 'tier3_browser_failed' }, async () => {})
    throw new ResolverError('tier_exhausted', 422, `Candidate resolution failed for '${candidate.title}'`, tried)
  }

  const tier2Attrs: Record<string, unknown> = { outcome: 'miss' }
  try {
    return await withSpan('resolver.tier2', tier2Attrs, async () => {
      const resolved = await resolveOnDemandTier2(metadata.vpid, metadata.title)
      tier2Attrs.outcome = 'win'
      return {
        ...resolved,
        programme_id: metadata.id,
        // Best-effort: only the brand→episode JSON route knows the child pid;
        // the browser extractor yields a vpid alone, so on-demand memory
        // simply does not accrue for those.
        episode_pid: metadata.episodePid ?? null,
      }
    })
  } catch (error) {
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, errorMessage(error))
    tried.push({ tier: 'tier2', reason: mapped.message })
    throw new ResolverError('tier_exhausted', 422, `Candidate resolution failed for '${candidate.title}'`, tried)
  }
}
