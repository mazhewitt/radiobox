# Catalog from the BBC podcast directory

## Why

The Tier 1 catalog is 4 hand-picked PIDs in `resolver/podcasts.yaml`. Every other programme request pays the worst path in the system: 8–15 s of silent Tier 3 Playwright search, then a best-guess play. The BBC publishes its full podcast directory as plain unauthenticated JSON at `https://www.bbc.co.uk/podcasts.json` (~675 KB). Verified 2026-07-03: 1,009 shows, every entry carrying `title`, `shortTitle` (= PID), `feedUrl` (working RSS), `networkId`, and `lastPublishDate`; 247 actively publishing, the rest still-resolvable archive; only 3 duplicate titles in the whole set. Swapping this in as the catalog source turns nearly every speech-programme request into a ~50 ms Tier 1 RSS resolution — the same feel as live radio — with zero new infrastructure.

This is slice 1 of `.scratch/on-demand-catalog-index/`; the provider-routing probe (slice 2) and Sounds-exclusives index (slice 3) build on it.

## What Changes

- **Add** a directory fetcher in the resolver: GET `https://www.bbc.co.uk/podcasts.json` at startup and every 24 h thereafter, parsed into the in-memory catalog map keyed by PID. Each entry stores `programme_id`, `title`, `feed_url`, `network_id`, `last_publish_date` — taken straight from the directory, no per-entry RSS fetch.
- **Add** best-effort snapshot persistence: the last successfully fetched directory JSON is written to disk and used as the startup source when the network fetch fails, so a resolver restart during a BBC outage does not empty the catalog.
- **Change** `mergedSearch.tier1Search()`'s corpus from the 4-entry RSS-warmed cache to the ~1,000-entry directory. Scoring, `HIGH_CONFIDENCE` threshold, single-candidate short-circuit, and the `rank_path_pre: catalog_short_circuit` log line are unchanged. Duplicate titles (3 cases) tie-break by most recent `last_publish_date`.
- **Add** a phonetic second pass (Double Metaphone) over directory titles. Phonetic-only matches never short-circuit; they contribute a below-`HIGH_CONFIDENCE` candidate to the merged set so a misheard "moral less" can still surface *More or Less* via the existing ranker instead of vanishing.
- **Remove** the per-entry RSS warm (`CatalogRefresher::warm()` fan-out) and the `latest_episode_vpid` / `latest_episode_title` fields. Verified: only `refresher.ts` itself references them; the play path (`tiers/tier1Rss.ts::resolvePodcast`) fetches and parses the RSS at play time regardless.
- **Remove** `resolver/podcasts.yaml` and its loader. All four current entries are in the directory. (If a show ever leaves the directory, a pin list can return as a follow-on — see design.md.)
- **Failure modes**: directory fetch failure keeps the previous in-memory catalog (or the disk snapshot at startup); no network and no snapshot logs one WARN and starts with an empty catalog — the merged path still serves everything via Tier 3, exactly as a catalog miss does today.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `podcasts`: the catalog source moves from an operator-maintained YAML pin list (RSS-warmed, 4 entries) to the BBC's own podcast directory (~1,000 entries, single daily fetch). Name resolution keeps title-score-based matching and gains a phonetic assist on the merged (non-short-circuit) path. The "malformed YAML PID fails startup" requirement is removed with the YAML.
- `content-resolution`: unchanged external semantics — same short-circuit gate, same merged-path behaviour on a Tier 1 miss. The only observable difference is that far more names now win at Tier 1.

## Impact

- **Code**:
  - New: `resolver/src/catalog/directory.ts` (fetch/parse/snapshot).
  - Modified: `resolver/src/catalog/refresher.ts` (becomes the directory refresh scheduler), `resolver/src/mergedSearch.ts` (corpus + tie-break + phonetic pass), resolver bootstrap in `resolver/src/index.ts`.
  - Deleted: `resolver/podcasts.yaml`, YAML loader, per-entry RSS warm, `latest_episode_*` fields.
  - New dependency: `double-metaphone` (npm, pure JS, no native build).
- **Runtime**: one ~675 KB GET at startup and once per day, replacing 4 RSS fetches per hour. In-memory footprint ~1–2 MB. No new container.
- **Operations**: no more YAML editing — "what's in my fast path" becomes "everything the BBC podcasts". Snapshot persistence is best-effort (see design.md for the container-volume question).
- **Out of scope**: falling back from a dead Tier 1 RSS feed to Tier 3 at play time (pre-existing behaviour, much rarer with BBC-maintained feed URLs; tracked in the journey map, opportunity 7); the orchestrator-side provider-routing probe (slice 2, separate change); Sounds-exclusive content not in the directory (slice 3); confirm-the-guess dialogue for phonetic-band matches (needs the clarification-window work).
- **Phase**: Phase 3 (current). Resolver-only; no satellite or orchestrator code touched.
- **Tiers / targets**: Tier 1 only; runs in the resolver container on the VM. The directory and RSS endpoints are public — no VPN dependency.
