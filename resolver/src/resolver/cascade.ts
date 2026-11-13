import { resolveLiveRadio as resolveLiveRadioTier2, resolveOnDemand as resolveOnDemandTier2, type LiveFeed } from '../tiers/tier2MediaSelector.js'
import { resolvePodcast as resolveTier1Rss } from '../tiers/tier1Rss.js'
import { resolveOnDemand as resolveOnDemandCandidate, type Candidate } from './vpidExtraction.js'
import { resolveBrandEpisodeVpid } from './brandEpisode.js'
import { BRAND_HREF_RE } from '../soundsHref.js'
import { ResolverError, type Resolved, type TriedTier } from '../types.js'
import { pickBestCandidate } from './candidatePick.js'
import { searchAudio, passesRelevanceFloor } from './searchAudio.js'
import type { ResolverDeps } from './index.js'
import type { LiveFeedDecision } from '../liveFeedDecision.js'
import { errorMessage } from '../fetchUtil.js'
import { ensureVpnReady } from '../vpnGate.js'
import { runTiers, skip, miss, type TierName, type TierEntry } from './tierSpans.js'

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

  let decision!: LiveFeedDecision
  const walk = await runTiers<Resolved>([
    ['tier1', skip('live_radio')],
    ['tier2', async () => {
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
      decision = forceFeed === 'ww'
        ? { feed: 'ww', degraded: true, basis: 'uk_play_failed' }
        : await deps.getLiveFeedDecision()
      const ukEligible = decision.feed === 'uk'
      const feed: LiveFeed = decision.feed

      const tier2Attrs: Record<string, unknown> = { outcome: 'miss', feed, degraded: decision.degraded, feed_basis: decision.basis }
      return { attrs: tier2Attrs, run: async () => {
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
      } }
    }],
    ['tier3', skip('live_radio_no_tier3')],
  ])
  if (walk.failure) {
    const error = walk.failure.error
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, errorMessage(error))
    tried.push({ tier: 'tier2', reason: mapped.message })
  }

  const result = walk.result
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
  // The gates run before any tier is attempted, so a gate failure is a cascade
  // entry whose three tiers all skip. The original error is rethrown untouched
  // so the HTTP kind/status/message stay byte-identical.
  try {
    await ensureVpnReady(deps.getVpnReadiness)
    ensureBrowserReady(deps)
  } catch (error) {
    if (error instanceof ResolverError && (error.kind === 'vpn_unavailable' || error.kind === 'browser_unavailable')) {
      await runTiers([['tier1', skip(error.kind)], ['tier2', skip(error.kind)], ['tier3', skip(error.kind)]])
    }
    throw error
  }

  const page = await deps.getPage()
  const result = await searchAudio(page, name, deps.log)
  // Pick among the floor-passing candidates only, so the gate and the
  // `relevance_gate` log line (which counts every candidate with the same
  // `passesRelevanceFloor`) cannot disagree: a top symmetric scorer that
  // fails the floor must not hide a lower-scoring candidate that passes it.
  // When the overall best passes, it is still the one chosen.
  const relevant = result.candidates.filter(c => passesRelevanceFloor(name, c))
  const chosen = pickBestCandidate(name, relevant)
  // The relevance floor. `pickBestCandidate` starts at -1, so on its own it
  // returns the top of the list even when that candidate shares NO token with the query —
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
  // Query-coverage floor (.scratch/search-improvements/17): one shared token
  // is also not enough when it is a minority of the query's words — "nonexistent-
  // brand-12345-xyzzy" must not auto-play "Russell Brand on Trial". See
  // MIN_QUERY_COVERAGE in candidatePick.ts. Resume sends the programme label
  // (not the "<programme> — <episode>" envelope title) so it passes.
  //
  // Tier1 was searched and missed; tier2/tier3 skip, nothing is worth resolving.
  if (!chosen) {
    const reason = result.candidates.length > 0 ? 'no_relevant_candidate' : 'no_candidates'
    await runTiers([['tier1', miss(reason)], ['tier2', skip(reason)], ['tier3', skip(reason)]])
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
    const walk = await runTiers<Resolved>([
      ['tier1', { attrs: tier1Attrs, run: async () => {
        try {
          const resolved = await resolveTier1Rss(candidate.programme_id, candidate.title, episodePid)
          tier1Attrs.outcome = 'win'
          return resolved
        } catch (error) {
          // Classify INSIDE the callback: `withSpan` emits from its own
          // `finally`, before anything the walk's caller could set.
          tier1Attrs.miss_reason = error instanceof ResolverError ? (error.reason ?? 'unknown') : 'unknown'
          throw error
        }
      } }],
    ])
    const error = walk.failure?.error
    // A catalog-listed programme whose feed is empty or missing still has a
    // Sounds brand: play its latest episode via tier 3 rather than failing the
    // turn (.scratch/search-improvements/11 unit 1). The tier1 span keeps its
    // miss_reason and the tier3 attempt follows it, so the fallback is visible.
    // Every other tier1 outcome keeps the tier1_path skips unchanged. A
    // pid-specific play (cold resume, episode selector) never falls back: the
    // brand's latest episode is not the episode that was asked for.
    if (!episodePid && error instanceof ResolverError && (error.reason === 'empty_feed' || error.reason === 'not_found')) {
      tried.push({ tier: 'tier1', reason: error.message })
      const brandCandidate: Candidate = { ...candidate, href: `/sounds/brand/${candidate.programme_id}`, source: 'tier3' }
      return await resolveViaTier3(deps, brandCandidate, tried, { tier1Fallback: true })
    }
    await runTiers([
      ['tier2', skip('tier1_path')],
      ['tier3', skip('tier1_path')],
    ])
    if (walk.failure) {
      const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, errorMessage(error))
      tried.push({ tier: 'tier1', reason: mapped.message })
      // A definitive miss (an `episode_pid` the feed does not carry) is not a
      // tier failure: the spec's "Unknown pid is a typed miss" wants the 404
      // unknown_entity to reach the caller unchanged, and the content-resolution
      // rule is that definitive not-found never collapses into tier_exhausted.
      if (mapped.kind === 'unknown_entity') throw mapped
      throw new ResolverError('tier_exhausted', 422, `Tier 1 RSS resolution failed for '${candidate.title}'`, tried)
    }
    return walk.result!
  }

  // Play-by-pid is a Tier 1 (RSS) affordance only: Tier 3 resolves a brand to
  // whatever episode the Sounds page currently points at and has no feed to
  // select from. An `episode_pid` here is ignored rather than failed — the
  // caller still gets the programme, which is the better of the two outcomes.
  if (episodePid) {
    deps.log.info({ programme_id: candidate.programme_id, episode_pid: episodePid }, 'episode_pid ignored on tier3 candidate')
  }

  return await resolveViaTier3(deps, candidate, tried, { tier1Fallback: false })
}

/**
 * The tier3 (VPID) → tier2 (MediaSelector) walk. With `tier1Fallback` the
 * tier1 span was already emitted by the failed RSS attempt, so no tier1 skip
 * is emitted, and a brand-lookup miss fails the walk instead of starting the
 * browser: the synthetic brand href is not a page the extractor knows.
 */
async function resolveViaTier3(
  deps: ResolverDeps,
  candidate: Candidate,
  tried: TriedTier[],
  opts: { tier1Fallback: boolean },
): Promise<Resolved> {

  // A brand href is a catalogue node, not a playable address — resolve it to
  // its current episode's vpid via the Programmes JSON API first, since that
  // works without a browser at all. Only fall through to the browser-based
  // extractor (which needs a ready browser + page) when the candidate isn't a
  // brand href, or the JSON lookup misses.
  const brandMatch = candidate.href.match(BRAND_HREF_RE)

  const tier3Attrs: Record<string, unknown> = { outcome: 'miss' }
  const tier2Attrs: Record<string, unknown> = { outcome: 'miss' }
  let metadata: { vpid: string; title: string; id: string; episodePid?: string }

  // Tier 3 (VPID acquisition) runs before tier 2 (MediaSelector) on this path.
  // ONE tier3 run covers VPID acquisition however it is obtained: the JSON
  // lookup and the browser fallback both sit inside it so dur_ms includes the
  // JSON path's cost (both Programmes requests can time out before the browser
  // fallback starts), and a JSON miss followed by a browser win stays one span.
  const walk = await runTiers<unknown>([
    ...(opts.tier1Fallback ? [] : [['tier1', skip('tier3_candidate')] as [TierName, TierEntry<unknown>]]),
    ['tier3', async () => {
      // A VPN gate failure aborts the walk after the tier1 skip, before tier 3 starts.
      await ensureVpnReady(deps.getVpnReadiness)
      return { attrs: tier3Attrs, run: async () => {
        if (brandMatch) {
          const brand = await resolveBrandEpisodeVpid(brandMatch[1])
          if (brand) {
            tier3Attrs.outcome = 'win'
            tier3Attrs.vpid_source = 'programmes_json'
            metadata = { vpid: brand.vpid, title: brand.title, id: candidate.programme_id, episodePid: brand.episodePid }
            return metadata
          }
          // Record that the cheap route was tried and missed, so the JSON path's
          // hit rate is derivable from the spans alone.
          tier3Attrs.brand_json = 'miss'
        }
        if (opts.tier1Fallback) {
          throw new ResolverError('upstream_bad', 502, `No playable brand episode for ${candidate.programme_id}`)
        }
        ensureBrowserReady(deps)
        const page = await deps.getPage()
        metadata = await resolveOnDemandCandidate(page, candidate)
        tier3Attrs.outcome = 'win'
        tier3Attrs.vpid_source = 'browser'
        return metadata
      } }
    }],
    // Tier 2 skips when tier 3 failed; `browser_unavailable` lets the archive
    // tell "browser down" from "tier2 unreached for some other reason".
    ['tier2', ({ failure }) => failure
      ? skip(isBrowserUnavailable(failure.error) ? 'browser_unavailable' : 'tier3_browser_failed')
      : { attrs: tier2Attrs, run: async () => {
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
      } }],
  ])

  if (walk.failure) {
    const { tier, error } = walk.failure
    // Browser readiness is a service-availability answer, not a tier outcome:
    // it must keep surfacing as 503 `browser_unavailable` exactly as it did
    // before this branch existed, rather than being folded into the
    // tier_exhausted mapping below.
    if (tier === 'tier3' && isBrowserUnavailable(error)) throw error
    const mapped = error instanceof ResolverError ? error : new ResolverError('upstream_bad', 502, errorMessage(error))
    tried.push({ tier, reason: mapped.message })
    throw new ResolverError('tier_exhausted', 422, `Candidate resolution failed for '${candidate.title}'`, tried)
  }
  return walk.result as Resolved
}

function isBrowserUnavailable(error: unknown): boolean {
  return error instanceof ResolverError && error.kind === 'browser_unavailable'
}
