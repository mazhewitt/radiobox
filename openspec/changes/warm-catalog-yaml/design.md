## Context

Post-Slice 3 the curated catalog has exactly one job: when the user says one of a small set of well-known names, skip the Chromium round-trip in `mergedAudioSearch` and play via Tier 1 RSS. Correctness is owned by the merged Tier 1 + Tier 3 path and the on-demand ranker; the catalog is purely a latency optimisation.

Today that optimisation is implemented as two static maps in [resolver/src/catalog.ts](resolver/src/catalog.ts) (`PODCASTS` for name→PID and `BRAND_LABELS` for PID→canonical title), plus a fully orphaned duplicate at [crates/radiobox-common/src/podcasts.rs](crates/radiobox-common/src/podcasts.rs) that has no callers and has drifted (8 entries, 4 with broken RSS feeds). The TS map relies on per-alias entries that need to be added by hand and verified by hand against the live RSS endpoint.

The user wants the source of truth to be a YAML list of programme IDs they listen to often, with a process inside the resolver that pulls each entry's RSS feed every hour and caches the latest episode's metadata. The matcher then scores the heard query against the **canonical title learned from RSS** rather than against an alias list.

Affected modules:
- `resolver/src/catalog.ts` (gutted), `resolver/src/mergedSearch.ts` (Tier 1 leg swapped), `resolver/src/index.ts` (bootstrap awaits warm), and one new module under `resolver/src/catalog/`.
- `crates/radiobox-common/src/podcasts.rs` and its `pub mod` line in [crates/radiobox-common/src/lib.rs](crates/radiobox-common/src/lib.rs).
- New runtime dependency: a YAML parser in the resolver. `js-yaml` is the standard choice and has no transitive concerns.

## Goals / Non-Goals

**Goals:**

- Replace static catalog maps with a single YAML file of PIDs as the source of truth.
- Keep the Tier 1 short-circuit external behaviour identical: same `rank_path_pre: catalog_short_circuit` log line, same `source: tier1` on the chosen candidate, same HIGH_CONFIDENCE/MARGIN gate.
- Eliminate alias-list maintenance — match on the brand title learned from the RSS `<title>` element using the existing `scoreTitle` from [resolveRoute.ts](resolver/src/resolveRoute.ts).
- Remove dead code: the orphan Rust module is deleted in the same change.
- Survive transient BBC outages without breaking resolver startup or unrelated entries.

**Non-Goals:**

- Caching the playable enclosure URL for true zero-fetch playback. We cache the latest-episode VPID; play time still resolves URL via `tiers/tier1Rss.ts`. URL-caching is a separate slice gated on a stability spike.
- Any change to the merged search itself, the ranker, or the play-time tier1 module.
- Adding a separate cron container, persistent storage, or a `/catalog` endpoint.
- New telemetry. The existing `rank_path_pre` log line continues to work.
- Hot-reload of `podcasts.yaml` without restart. A restart is fine for this user.
- A migration path for existing deployments — there are no end-user consumers; cut cleanly.

## Decisions

### Decision 1: YAML lists PIDs only, no aliases

```yaml
podcasts:
  - b006qykl   # In Our Time
  - b006qnmr   # Desert Island Discs
  - b006qpgr   # Woman's Hour
  - b006qnx3   # The Food Programme
```

The matcher computes `scoreTitle(heardName, cachedBrandTitle)` for each entry and short-circuits when a single entry crosses `HIGH_CONFIDENCE`. Comments next to PIDs are for the human; they are not parsed.

**Why:**
- The current alias lists ("iot", "did", "did", "womenshour", etc.) exist because exact-match against a normalised string is brittle. `scoreTitle` already handles tokenised matching with article/suffix stripping (it's what the merged path uses), so we get the same matching behaviour for free.
- If "iot" doesn't score high enough against "In Our Time" to short-circuit, the request falls through to the merged Tier 1 + Tier 3 path which resolves it correctly via search. The cost of a miss is one Chromium round-trip, not a 404.
- The user is the only operator. A flat PID list is editable in seconds.

**Alternatives considered:**
- *PID + per-entry alias list*: more deterministic for nicknames, but reintroduces the maintenance burden the user wants to escape.
- *PID + free-form `name:` for matching*: same as above, weaker than letting the canonical RSS title win.

### Decision 2: Cache VPID, not the playable URL

Each cache entry is `{ programme_id, brand_title, latest_episode_vpid, latest_episode_title, fetched_at }`. Play time still calls into `tiers/tier1Rss.ts` to turn the VPID into a playable enclosure URL.

**Why:**
- BBC enclosure URLs may be signed or rotated; caching them risks serving an URL that 404s between hourly ticks. We have no measurement of stability over a 1-hour window.
- VPIDs are stable identifiers. Caching VPID still saves the Tier 3 search round-trip (the dominant latency source) and, because we already know the right episode, the play-time RSS fetch becomes a targeted lookup of a known item rather than a parse-and-rank.
- URL-caching is a clean follow-on once a small spike confirms stability. Today's change should not block on that spike.

**Alternatives considered:**
- *URL-cache from day one*: gives true zero-fetch playback for cached brands. Rejected for v1 due to unmeasured staleness risk.
- *No episode metadata, brand-only*: simpler, but loses the "we already know the right episode" property and converges on today's behaviour.

### Decision 3: In-process timer, not a separate container

The refresher lives inside the resolver Fastify process. On startup it awaits a parallel fan-out of RSS fetches, populates the in-memory map, and sets a `setInterval` for 1-hour refreshes. No new Quadlet unit, no shared volume, no IPC.

**Why:**
- The catalog is ~10 entries. Parallel warm-up is sub-second; the cost of awaiting it before `app.listen` is invisible to operators.
- A separate container survives resolver restarts and adds observability boundaries we don't need at this scale. Pay for it when the catalog is too big to warm in <1s.
- Keeping the cache in-memory means there is no on-disk cache to invalidate or migrate.

**Alternatives considered:**
- *Quadlet timer + writes JSON to a shared volume read by the resolver*: more moving parts, no benefit at this size.
- *Lazy-load on first request*: deferring warm-up to first traffic adds a cold-cache cliff for that first user request. Awaiting before `listen` is simpler.

### Decision 4: Await initial warm before binding the HTTP listener

In [index.ts:280-286](resolver/src/index.ts#L280-L286), the new step inserts between `launchBrowser()` and `app.listen()`. If warm-up takes longer than expected (e.g. BBC slow), we hold off accepting traffic; the supervisor's existing health-check timeout governs the upper bound.

**Why:**
- The first request after restart never sees a cold cache.
- Failure of warm-up does not abort startup; we continue with whatever entries succeeded. An empty cache is a valid state — every request just goes through the merged path, which is the existing behaviour.

### Decision 5: Per-entry resilience with stale-on-failure

- Per-entry RSS fetch failure → keep the previous cached value (if any), log a warning. Do not evict on transient failure.
- Whole-tick failure (e.g. all entries time out) → leave the existing cache untouched, log, retry next tick.
- A YAML PID with no RSS feed at all → the very first warm logs once at WARN and excludes the PID from the cache. It does not get periodically re-probed; require a restart to re-include.
- A YAML entry whose PID is not in the canonical regex `/^b[0-9a-z]{7}$/` → fail loudly at YAML load time (refuse to start). Format errors should be obvious to the human editing the file.

**Why:**
- BBC feeds occasionally return 5xx briefly. Eviction-on-failure would oscillate the catalog membership; stale-but-valid is strictly better than empty.
- A permanent no-RSS entry is a misconfiguration — surface it once, not every hour.
- A bad PID is operator error and should not start a server in a degraded state.

### Decision 6: Delete the orphan Rust module in the same change

`crates/radiobox-common/src/podcasts.rs` and its export in `lib.rs` go in the same PR.

**Why:**
- The module is unused (verified: zero callers in `crates/`).
- It contains the *old* 8-entry list including the four broken-RSS entries removed from `catalog.ts`. Leaving it is a future drift trap.
- The user asked for the cleanup explicitly.

## Risks / Trade-offs

- **Risk: scoreTitle threshold coupling.** The new matcher uses the same `HIGH_CONFIDENCE` (0.9) as the merged path's short-circuit. Lowering it later to make alias-like matches succeed for the catalog could relax the merged path too. → Mitigation: keep the same threshold for v1; if a name needs to win that doesn't score, treat that as the "operator wants an alias" trigger and design Decision 1's alternative as a follow-on.
- **Risk: cache staleness for new episodes.** A new episode published 0–60 min before a voice request will still resolve to the *previous* episode VPID. → Mitigation: BBC podcasts publish at most daily; a 1-hour staleness window is acceptable for v1. The play-time RSS fetch in `tiers/tier1Rss.ts` still happens, so the actual enclosure played comes from the live feed, not the cached VPID — the staleness is only at the "which VPID we hand to RSS" step.
  - **Note**: this is worth confirming during implementation. If `tier1Rss.ts` plays the most-recent enclosure regardless of the VPID we passed, the cached VPID is purely advisory. If it filters to the cached VPID, staleness is a real concern. The implementer should resolve this before merging — see Open Question 1.
- **Risk: YAML edit doesn't take effect until restart.** A user adding "play X" to their list and not realising they need to restart. → Mitigation: document in the YAML header comment. Hot-reload is a future nicety.
- **Risk: scoreTitle behaviour against canonical RSS titles is untested for some brands.** Some BBC feeds prepend "BBC" or use parenthetical disambiguators in `<title>`. → Mitigation: include a small test that runs the matcher against a snapshot of canonical titles for the YAML entries; surface any below-threshold scores during dev so the operator can decide whether to add an alias mechanism (see follow-on).
- **Risk: spec scenario "more or less via Tier 1" is removed.** The existing [podcasts spec](openspec/specs/podcasts/spec.md) has a scenario asserting `b006qshd` resolves via Tier 1 short-circuit. That brand has no RSS feed and the deployed `catalog.ts` already does not list it. → Mitigation: the delta spec removes the obsolete scenario as a side effect. This is a correction of pre-existing drift, not a new behaviour change.
- **Trade-off: an empty cache is a valid state.** If BBC is unreachable at startup, the resolver still serves traffic — every request just goes through the merged path, which is what would happen if the catalog were empty. This is intentional: catalog is optimisation, not gate.

## Migration Plan

There are no deployed end-user consumers of the resolver beyond this development setup. No staged rollout is required.

1. Land the change. The resolver image rebuild includes the new `podcasts.yaml` (committed to the repo, baked into the container at build time per existing Quadlet flow).
2. On VM deploy: container restarts; warm-up runs against the existing podcast set; first request after `listen()` already has a populated cache.
3. Rollback: revert the change. No persistent state on disk to clean up.

## Open Questions

1. **VPID-cache effect on play-time RSS resolution.** ✅ Resolved 2026-05-06: `tiers/tier1Rss.ts` does NOT accept a VPID parameter. It uses `programmeId` only to construct the RSS feed URL, then always plays `items[0]` (the most-recent enclosure). The cached VPID in `CatalogEntry` is therefore **advisory** — it tells us which episode was latest at warm-up time but has no effect on play-time behaviour. Freshness is entirely governed by the live RSS fetch at play time. The 1-hour staleness window in the cache is not a correctness concern.
2. **Should the YAML live in the repo or in deploy config?** Repo means a code change to add a podcast (acceptable for a solo project); deploy config means it can vary per environment (overkill for now). v1: commit to the repo at `resolver/podcasts.yaml`. Reconsider only if there's ever a reason to vary the list per deployment.
