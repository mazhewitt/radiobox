## 1. Resolver dependency setup (vm)

- [x] 1.1 Add `js-yaml` (and `@types/js-yaml`) to `resolver/package.json` and run install; verify the resolver still builds with `npm run build`
- [x] 1.2 Confirm `tiers/tier1Rss.ts` behaviour at play time — does it filter to a passed-in VPID or always play the most-recent enclosure? Record the answer in `design.md`'s Open Question 1, since it affects how load-bearing the cached VPID is

## 2. YAML source of truth (vm)

- [x] 2.1 Create `resolver/podcasts.yaml` with the four current curated brands as a starting list (`b006qykl`, `b006qnmr`, `b006qpgr`, `b006qnx3`) and a header comment explaining the file's role and the "restart to take effect" semantic
- [x] 2.2 Validate the YAML schema at load time: each entry must match `^b[0-9a-z]{7}$`; any non-match throws and prevents startup

## 3. Catalog refresher module (vm)

- [x] 3.1 Add `resolver/src/catalog/refresher.ts` exporting a `CatalogRefresher` class (or equivalent) with: `warm(): Promise<void>` (parallel fan-out fetch of every YAML PID), an in-memory `Map<programme_id, CatalogEntry>` accessor, and a `start(): void` method that schedules a 1-hour `setInterval`
- [x] 3.2 Define `CatalogEntry` as `{ programme_id, brand_title, latest_episode_vpid, latest_episode_title, fetched_at }`. Parse it from the RSS feed's `<title>` and first `<item>` (mirroring whatever `tiers/tier1Rss.ts` already does for episode extraction)
- [x] 3.3 Implement per-entry resilience: a fetch failure during `warm()` for an entry that has no prior cached value logs a single WARN and excludes the PID from the cache for that process lifetime; a failure during a periodic refresh keeps the previous cached value and logs a WARN
- [x] 3.4 Make the periodic timer fire-and-forget (catch and log inside the interval callback) so a refresh failure cannot bubble into an unhandled rejection
- [x] 3.5 Unit-test the refresher against a mocked RSS fetch: success populates the cache; per-entry failure on first warm omits the entry; per-entry failure on refresh keeps the prior value

## 4. Wire the cache into the merged search (vm)

- [x] 4.1 In `resolver/src/mergedSearch.ts`, change `tier1Search()` to iterate the in-memory cache, score each entry's `brand_title` against the heard `name` using `scoreTitle`, and return at most one candidate (highest scorer) with the existing `Candidate` shape — `{ programme_id, title, href: '/sounds/brand/<id>', source: 'tier1' }`
- [x] 4.2 Confirm the existing short-circuit in `mergedAudioSearch` continues to work without changes: same `HIGH_CONFIDENCE` threshold, same single-candidate fast path, same `rank_path_pre: catalog_short_circuit` log line
- [x] 4.3 Update or add a unit test for `mergedSearch` that asserts the Tier 1 leg returns the right entry when the cache holds a high-scoring brand title

## 5. Bootstrap and lifecycle (vm)

- [x] 5.1 In `resolver/src/index.ts::start()`, after `launchBrowser()` and before `app.listen(...)`, instantiate the `CatalogRefresher`, `await refresher.warm()`, then call `refresher.start()` to begin the periodic ticker
- [x] 5.2 Pass the refresher (or its read-only accessor) to `mergedSearch` via dependency injection or a module-level setter so production code uses the real cache and tests can substitute fakes
- [x] 5.3 Verify resolver startup logs both the count of cached entries and the count of YAML entries (to make excluded entries visible)

## 6. Remove dead static catalog (vm)

- [x] 6.1 Delete the `PODCASTS` and `BRAND_LABELS` constants and the `resolvePodcastId` / `getBrandLabel` exports from `resolver/src/catalog.ts`. The `STATIONS` map and `resolveStationId` are unrelated and stay
- [x] 6.2 Update any remaining importers of the removed exports (besides `mergedSearch`, which is rewritten in step 4) to fail at typecheck — fix or delete those call sites
- [x] 6.3 Run `npm run typecheck` and `npm test` for the resolver to confirm nothing else depended on the removed exports

## 7. Remove orphan Rust podcasts module (laptop)

- [x] 7.1 Delete `crates/radiobox-common/src/podcasts.rs`
- [x] 7.2 Remove the `pub mod podcasts;` declaration in `crates/radiobox-common/src/lib.rs`
- [x] 7.3 Run `cargo build --workspace` to confirm zero callers
- [x] 7.4 Run `cargo test --workspace` to confirm no test depended on it

## 8. Specs sync and validation

- [x] 8.1 Update the existing `openspec/specs/podcasts/spec.md` and `openspec/specs/content-resolution/spec.md` per the change's delta files (or run the OpenSpec sync flow) so the deployed spec matches the new requirements
- [x] 8.2 Run `openspec validate warm-catalog-yaml --strict` and address any reported issues

## 9. Live verification

- [x] 9.1 Build and deploy the resolver image to the UTM dev VM (the only location where Tier 3 + UK egress are reliable per CLAUDE.md). Remind the user to enable the UK VPN before testing
- [x] 9.2 Voice-test "play in our time" via the orchestrator and confirm the resolver logs `rank_path_pre: catalog_short_circuit` and `source: tier1`, and that no Chromium round-trip happens for that request
- [x] 9.3 Voice-test "play the kitchen cabinet" (not in YAML) and confirm the merged path runs (Tier 3 + RSS-promote-at-merge) and the show plays end-to-end — no regression from the existing behaviour
- [x] 9.4 Add a non-RSS PID (e.g. `b006qj9z` "Today") to `resolver/podcasts.yaml`, restart, and confirm: startup completes, the WARN line for the excluded PID appears once, and unrelated catalog entries still short-circuit. Then revert the YAML
