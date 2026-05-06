## Why

The Tier 1 curated catalog is a hand-coded map in [resolver/src/catalog.ts](resolver/src/catalog.ts) (4 brands) and a fully orphaned duplicate in [crates/radiobox-common/src/podcasts.rs](crates/radiobox-common/src/podcasts.rs) (8 brands, no callers). The two copies have already drifted, the alias lists need maintenance, and "playable now" is asserted by hand at edit time rather than verified continuously. This change replaces the static maps with a tiny YAML list of programme IDs and a process inside the resolver that refreshes each entry's latest-episode metadata from RSS every hour.

## What Changes

- **Add** `resolver/podcasts.yaml` — a list of BBC programme IDs the user listens to often. PIDs only; no aliases.
- **Add** an in-resolver catalog refresher that fetches `https://podcasts.files.bbci.co.uk/<pid>.rss` for every YAML entry on startup and every 1 hour, and keeps the result in an in-memory map keyed by PID. Each entry stores the canonical brand title, the latest episode's VPID, the latest episode title, and `fetched_at`.
- **Change** `mergedSearch.tier1Search()` to consult the in-memory cache. Matching swaps from "exact alias lookup against a hardcoded map" to "score the heard name against each cached brand title using existing `scoreTitle`, return the entry whose score crosses `HIGH_CONFIDENCE`." Short-circuit semantics (single Tier 1 candidate at HIGH_CONFIDENCE wins, Tier 3 is fired-and-forgotten) are unchanged.
- **Remove** `BRAND_LABELS` and `PODCASTS` constants from [resolver/src/catalog.ts](resolver/src/catalog.ts), along with `resolvePodcastId`/`getBrandLabel` exports. Canonical-PID-as-name handling stays at the call site via the existing regex.
- **Remove** [crates/radiobox-common/src/podcasts.rs](crates/radiobox-common/src/podcasts.rs) and its `pub mod podcasts;` line in [lib.rs](crates/radiobox-common/src/lib.rs). It is dead code with stale entries.
- **Update** the resolver bootstrap to await the initial catalog warm before binding the HTTP listener so the first request never sees a cold cache.
- **Failure modes**: per-entry RSS fetch failure keeps the previous cached value and logs a warning. A YAML PID with no RSS feed at all is logged once at startup and excluded from the cache. A whole-cron failure leaves the existing cache in place.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `podcasts`: alias-list-based name resolution becomes title-score-based name resolution; the catalog source moves from a static map to a YAML-driven RSS-warmed cache. Catalog membership is now declared by PID in `resolver/podcasts.yaml`. The pre-existing scenario asserting "more or less" resolves via Tier 1 short-circuit is removed (its RSS feed 404s — already inconsistent with the deployed `catalog.ts`).
- `content-resolution`: the Tier 1 leg of the merged on-demand path swaps its data source. External behaviour — `rank_path_pre: catalog_short_circuit` log line, `source: tier1` on the chosen candidate, the HIGH_CONFIDENCE/MARGIN gate, and merged-path semantics when no Tier 1 entry wins — is unchanged.

## Impact

- **Code**:
  - New: `resolver/podcasts.yaml`, `resolver/src/catalog/refresher.ts` (or sibling).
  - Modified: `resolver/src/catalog.ts`, `resolver/src/mergedSearch.ts`, resolver bootstrap (`server.ts` or equivalent), `crates/radiobox-common/src/lib.rs`.
  - Deleted: `crates/radiobox-common/src/podcasts.rs`.
- **Runtime**: ~4–10 RSS HEAD/GET requests at resolver startup (parallel; sub-second on the VM) and again every hour. No new container, no new persistent storage. Stale cache survives transient BBC outages up to the next successful refresh.
- **Operations**: the YAML file is the only edit point for "what's in my fast path." Adding or removing entries is a YAML edit + resolver restart.
- **Out of scope**: caching the playable enclosure URL for true zero-fetch playback (deferred follow-on; depends on a BBC URL-stability spike), changes to the merged search itself, the ranker, the play-time `tier1Rss.ts` module, or telemetry/metrics on short-circuit hit rate.
- **Phase**: Phase 3 (current). Resolver-only change; no satellite or orchestrator code touched.
- **Tiers / targets**: Tier 1 only; runs in the resolver container on the VM. No VPN dependency for catalog refresh (RSS is public).
