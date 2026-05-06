## Context

After `unify-play-tools` shipped, the on-demand path looked like:

```
   user → ranker (orchestrator) → chosen candidate
                                    │
                                    ▼ resolveChosenCandidate (resolver)
                                    │
   if candidate.source === 'tier1': RSS by <id>.rss → mpv
   else (tier3):                    navigate /sounds/<kind>/<id>
                                    extract VPID via playable_item regex
                                    POST mediaset/apple-ipad-hls/vpid/<vpid>
                                    → MediaSelector → mpv
```

The Tier 3 path's MediaSelector call returns `selectionunavailable` for nearly every brand episode VPID. The `non-rss-brand-playback-spike` (archived 2026-05-06) discovered three things:

1. **No clean Bearer auth path exists.** Replaying every captured token (`ckns_atkn`, `ckns_idtkn`, `ckns_jwt`, `ckns_id`) as `Authorization: Bearer <X>` against the `apple-ipad-hls/vpid` shape returned `tokeninvalid` for all four.
2. **The BBC web player itself doesn't use Bearer auth.** Its MediaSelector calls go to `mediaset/pc/cvid/urn:bbc:pips:pid:<vpid>` with `credentials: "same-origin"` (no headers, cookies attached automatically by the browser).
3. **That different URL shape works anonymously.** Calling `pc/cvid` from the `bbc` netns with no cookies and no headers returns HTTP 200 with signed time-limited URLs. mpv plays them with no `--cookies`, no `Authorization`, no config.

The follow-on probes (2026-05-06 explore session) verified the answer holds across 7 brands (5 no-RSS, 2 RSS-having), failure modes are predictable (HTTP 404 + `selectionunavailable` for any unservable VPID), and a 28+ minute mpv burn ran clean inside the resolver container. That was strong enough to commit to the design.

A second observation came out of the spike that's worth shipping in the same change: the `unify-play-tools` proposal text said "the merged set includes Tier 1 entry for any brand with a public feed", but the implementation only includes brands explicitly in the curated `catalog.ts` (4 unique entries). Several non-curated brands (The Kitchen Cabinet, In Our Time when not catalog-hit, etc.) have working RSS feeds that the merge step doesn't currently find. Adding a parallel `<id>.rss` HEAD probe for Tier 3 brand candidates closes that gap and brings implementation in line with what the spec already claims.

## Goals / Non-Goals

**Goals:**
- "play PM" produces audio. So do "play today", "play more or less", "play from our own correspondent", "play the rest is history", "play the kitchen cabinet". Verified end-to-end against UTM in the change's "Done when" criteria.
- The resolver uses one MediaSelector URL shape for on-demand audio, not two. The legacy `apple-ipad-hls/vpid` path is removed.
- The resolver's MediaSelector failure log surfaces the `mediaset` and BBC `result` field, so the next API change is observable instead of mysterious.
- RSS-having brands play via Tier 1 RSS even when not in the curated catalog. The catalog stays as a latency optimisation but is no longer the only Tier 1 source.
- Catalog short-circuit (the deterministic-clear fast path for "play in our time") is preserved end-to-end. No regression.

**Non-Goals:**
- Header-based authentication for MediaSelector. The spike proved no clean path exists; this change avoids the authenticated-session world entirely.
- Browser-driven playback fallback (option B from the spike). Not needed — option D handles every case the spike tested.
- Removing the curated catalog. Demoted to an optimisation by `unify-play-tools`, kept as such here.
- Changes to the orchestrator's ranker, the voice intent layer, the `play_audio` tool, or any of the four orchestrator-side capabilities. The change is resolver-internal except for the (additive) log fields.
- The session-lifecycle cleanup (B and C from the explore session): `/health` reporting authenticated-by-file-existence, bootstrap auto-login. Worth a separate change once the auth surface stabilises post-D.
- Long-burn durability beyond what the spike already proved (~28 minutes uninterrupted). Episode-long playback (62 min) is a "Done when" item but anything beyond a single episode is left to operational monitoring.

## Decisions

### Decision 1: One MediaSelector shape for on-demand, no parallel paths

The resolver's `resolveOnDemand` calls only `mediaset/pc/cvid/urn:bbc:pips:pid:<vpid>` after this change. There is no fallback to `apple-ipad-hls/vpid` if the new shape fails — both shapes have the same failure mode (`selectionunavailable`) for unservable VPIDs, so a fallback adds no recovery, only latency.

**Alternatives considered:**
- Try `apple-ipad-hls/vpid` first, fall back to `pc/cvid` on `selectionunavailable`. Rejected: the new shape is strictly more permissive; nothing the legacy shape returns that the new shape doesn't.
- Try both in parallel and pick the first success. Rejected: doubles outbound traffic for no recovery benefit.
- Keep the legacy shape behind a feature flag for rollback. Rejected: pre-production, no need for blue/green; if the change misbehaves, revert the commit.

**Why this:** The new shape is the one BBC's own player uses; matching the player is the most stable target. The legacy shape was a documentation artefact, not a contract.

### Decision 2: RSS-promote-at-merge probes only `/sounds/brand/<id>` candidates

The `unify-play-tools` proposal text promised "merged set includes Tier 1 entry for any brand with a public feed" but the implementation only includes catalog brands. This change adds a parallel RSS HEAD probe at merge time, but **only for Tier 3 candidates whose href is `/sounds/brand/<id>`**.

`/sounds/play/<id>` (episode hrefs) and `/sounds/series/<id>` are excluded:
- Episode hrefs: RSS-by-VPID isn't a thing. Episode-level streams come from MediaSelector with the new shape.
- Series hrefs: rare in current fixtures; could be folded in later but adds another probe class with uncertain payoff. Defer.

**Alternatives considered:**
- Probe RSS for every Tier 3 candidate. Rejected: wasted requests for play hrefs that have no RSS endpoint at all.
- Maintain a "brands known to have RSS" cache server-side, populated lazily. Rejected: adds state and cache invalidation; explicit "no caching" guidance from the operator. Defer to a future latency-optimisation change once usage data is gathered.

**Why this:** narrow probe to the candidate type that has a meaningful RSS URL convention. Cheap, safe, predictable.

### Decision 3: HEAD, not GET, for the RSS probe

The probe issues `HEAD https://podcasts.files.bbci.co.uk/<id>.rss` with a 5-second timeout. A 200 means the feed exists; the actual content is fetched at play time by the existing `resolveTier1Rss` helper.

**Alternatives considered:**
- GET the feed at probe time and pass the metadata down. Rejected: doubles bandwidth for an RSS feed we re-fetch at play time anyway. The merge step's only output is "is this a Tier 1 candidate?"; binary HEAD answers that.
- Cache the result. Rejected per Decision 2's rationale — defer to a separate latency change.

**Why this:** smallest surface that answers the question; minimal coupling to the eventual play-time fetch.

### Decision 4: Failure log surfaces `mediaset` and BBC's `result` field

When MediaSelector returns a non-success body, the resolver logs:

```
{ "level": "warn", "msg": "MediaSelector returned non-success",
  "mediaset": "pc",
  "vpid": "m002vycq",
  "bbc_result": "selectionunavailable",   // or "tokeninvalid", etc.
  "request_url": "...",
  "duration_ms": <int> }
```

These fields are also propagated into the `tried` array's reason text on a `tier_exhausted` error response, so callers can debug from the response body alone.

**Why this:** the wrong-mediaset bug took ~weeks to find because today's failure surface is just `"MediaSelector returned selectionunavailable for <vpid>"`. The new fields make the next BBC API change a 10-minute investigation instead of a multi-day spike.

### Decision 5: VPID extraction strategy is unchanged but explicitly documented

The resolver's `resolveOnDemand` already navigates the candidate's play page and extracts the VPID via the `playable_item` regex. The spike confirmed this is the *correct* VPID for MediaSelector — different from the URL slug VPID on the brand page (`page_vpid` vs `media_vpid`).

This change adds a comment documenting the distinction so future refactors don't collapse them, but no code change is needed.

**Risk acknowledged:** the brand page may change layout, breaking the `playable_item` regex. The spike's existing fallback strategies in `resolveOnDemand` (Strategy 2: `vpid` field; Strategy 3: whole-page regex; Strategy 4: `data-vpid` attribute) provide some resilience. If they all fail, the resolver returns `unknown_entity` — the orchestrator surfaces a clear error rather than silently playing the wrong content.

### Decision 6: No coordinated deploy / no flag

Pre-production. Ship the change atomically: the resolver image rebuilds, gets deployed via `make deploy-utm`, and existing live integration tests for "play in our time" / "play desert island discs" verify no regression. New tests for "play PM" / etc. verify the new path works. If anything breaks, revert.

## Risks / Trade-offs

- **[Risk] BBC could change the `pc/cvid` shape.** The mitigation is the new logging in Decision 4 — when the new shape stops returning success, the failure log says exactly which mediaset + result, and the next investigation is short. The spike's discovery process (capture wire-level player call → replay → confirm anonymous) is also documented in the archived spike so re-deriving the next answer is repeatable.
- **[Risk] Some brand has working `apple-ipad-hls` but not `pc/cvid`.** Not observed in any of the 7 brands tested. If a user reports a regression, the failure log gives us the brand and we can check both shapes by hand. Pre-production blast radius is small.
- **[Risk] The signed URL's `authExpires` is shorter than a full episode.** The spike captured `authExpires` ~4 hours; episodes are typically <90 minutes; a 28-minute burn ran clean. If a longer-form audiobook episode (~5+ hours) hits this, the URL expires mid-stream. Mitigation: not in scope for this change; observability gives us the failure mode if a user hits it. A future change could re-resolve on `authExpires` boundary.
- **[Risk] RSS HEAD probe latency adds to merge time.** Probes run in parallel with Tier 3 search and the existing Tier 1 leg, so they only extend total merge time when slower than both. A 5-second cap prevents the probe from holding the response. The catalog short-circuit path is unaffected (Tier 1 catalog hit returns before the probe is even started; for non-short-circuit paths Tier 3 is the long pole regardless).
- **[Risk] BBC's RSS endpoint rate-limits the probe IP.** Theoretically possible but the probes are HEAD-only and per-request (one probe per merge call's brand candidates). Doesn't fan-out. If observed, can be mitigated with a small client-side cache (deferred per Decision 2).
- **[Trade-off] No JWT/header path means future content classes that BBC restricts to authenticated users won't play.** The spike's `tokeninvalid` finding suggests that even with a JWT we wouldn't get further. The web player uses cookie-based same-origin and we deliberately avoided that path. If a future content class requires auth, we revisit option B (browser-playback) at that time.
- **[Trade-off] The merge step now does I/O during the merge, not just data transformation.** Today's merge is pure dedupe; the new merge issues HTTP. Conceptually a step backward, but the I/O is bounded (HEAD, 5s, only brand candidates) and the alternative is a stateful cache that explicit guidance ruled out.
