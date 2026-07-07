## 1. Directory fetch module (vm)

- [x] 1.1 Add `resolver/src/catalog/directory.ts`: fetch `https://www.bbc.co.uk/podcasts.json` (10 s timeout), parse into `Map<programme_id, CatalogEntry>` where `CatalogEntry = { programme_id, title, feed_url, network_id, last_publish_date }` (`shortTitle` is the PID). Skip and count entries missing `title` or `feedUrl`; log the skip count
- [x] 1.2 Save a fixture copy of `podcasts.json` (trimmed to ~20 representative entries incl. the More or Less duplicate pair) under the resolver test fixtures; unit-test parse, field mapping, and malformed-entry skipping against it
- [x] 1.3 Snapshot persistence: after a successful fetch, write the raw JSON to `RADIOBOX_CATALOG_SNAPSHOT_PATH` (best-effort — a write failure logs WARN and continues); on startup network failure, load and parse the snapshot; on neither, WARN once and return an empty catalog
- [x] 1.4 Unit tests for the failure ladder: network ok → snapshot written; network fail + snapshot present → snapshot used; both fail → empty catalog, no throw

## 2. Refresher becomes the directory scheduler (vm)

- [x] 2.1 Rework `resolver/src/catalog/refresher.ts`: drop the per-entry RSS warm and the `latest_episode_vpid` / `latest_episode_title` fields; `warm()` becomes the single directory fetch (with snapshot fallback), `start()` keeps the 1-hour ticker but only re-fetches when the snapshot is older than 24 h
- [x] 2.2 Keep the failure posture: a failed tick preserves the in-memory catalog and retries next tick; catch-and-log inside the interval callback (no unhandled rejection)
- [x] 2.3 Update refresher unit tests: warm-from-fixture populates ~N entries; tick before 24 h does not fetch; tick after 24 h fetches; failed tick keeps prior entries
- [x] 2.4 Startup logging: log catalog entry count and source (`network` | `snapshot` | `empty`) so degraded starts are visible

## 3. Merged search over the directory corpus (vm)

- [x] 3.1 Point `tier1Search()` in `resolver/src/mergedSearch.ts` at the directory catalog: score every entry title with the existing `scoreTitle`, return at most one candidate (highest scorer ≥ `HIGH_CONFIDENCE`), same `Candidate` shape and `source: 'tier1'`
- [x] 3.2 Score tie-break: on equal scores, prefer the entry with the most recent `last_publish_date`; unit-test with the More or Less duplicate pair from the fixture
- [x] 3.3 Confirm short-circuit semantics unchanged: single Tier 1 candidate at `HIGH_CONFIDENCE` still short-circuits Tier 3 and still logs `rank_path_pre: catalog_short_circuit` (existing tests keep passing)
- [x] 3.4 Sanity-check `tier1Search` latency over ~1,000 entries stays trivial (linear `scoreTitle` scan; no index needed — assert in a test that a scan completes well under the existing search budget)

## 4. Phonetic assist (vm)

- [x] 4.1 Add `double-metaphone` to `resolver/package.json`; precompute the encoding for each catalog title at fetch/parse time and store it on the entry
- [x] 4.2 When the token-overlap pass yields no `HIGH_CONFIDENCE` winner, run the phonetic pass; a phonetic hit contributes a merged-set candidate capped below `HIGH_CONFIDENCE` (per design D6) and never short-circuits
- [x] 4.3 Unit tests: "moral less" surfaces More or Less as a below-threshold candidate; a phonetic-only match does not short-circuit; an exact title still wins over a phonetic collision

## 5. Remove the YAML pin list (vm)

- [x] 5.1 Delete `resolver/podcasts.yaml`, its loader, and the PID-format startup validation; remove `js-yaml` from `resolver/package.json` if nothing else imports it
- [x] 5.2 `npm run typecheck` and `npm test` in `resolver/` to flush dangling imports (refresher DI seam into `mergedSearch` stays, just carries the new entry shape)

## 6. Specs sync and validation

- [x] 6.1 Apply the delta in `specs/podcasts/spec.md` to the canonical `openspec/specs/podcasts/spec.md`
- [x] 6.2 Run `openspec validate catalog-from-podcast-directory --strict` and fix anything reported

## 7. Live verification (vm)

- [x] 7.1 `make test-local`, then deploy the resolver to the Fusion VM and run `make test-all` (2026-07-06: deploy first failed on a task-5.1 leftover — `resolver/Containerfile` still `COPY podcasts.yaml`; line removed. All local + VM e2e stages green EXCEPT the pre-existing `follow-up-clarify-e2e.sh` class 3, an environmental gemma regression under Ollama 0.31.1 unrelated to this change — see `.scratch/clarify-vague-request-ollama-0311/`)
- [x] 7.2 Voice-test a show that was never in the old YAML — "play more or less" — and confirm the resolver logs `rank_path_pre: catalog_short_circuit`, `source: tier1`, no Chromium round-trip, and playback starts in ~1 s (verified: `catalog_short_circuit`, tier1_count=1, tier3_brands_probed=0, tie-break chose p02nrss1; turn 5.0 s vs 15.2 s on the merged path, mpv first_playing 1.6 s after play)
- [x] 7.3 Voice-test the old curated four ("play in our time") — no regression (verified: short-circuit, b006qykl, turn 5.9 s)
- [x] 7.4 Voice-test a Sounds-exclusive name absent from the directory and confirm the merged Tier 3 path still serves it (catalog miss must not 404) (verified with "play the piano room" → tier3, m001485m playing; "live lounge"/"sounds of the 90s" also served by /resolve/candidates with HTTP 200)
- [x] 7.5 Restart the resolver with the VM's network to bbc.co.uk blocked. NOTE (per design D3 correction): with the default snapshot path and the Quadlet `podman rm -f` on every start, a restart currently begins from an **empty** catalog (source `empty`, Tier 3 serves everything), NOT the snapshot — confirm that degraded-but-serving behaviour and that no request 404s solely on the empty catalog, then unblock. Snapshot-from-restart is only expected once task 8.1 wires cross-restart persistence. (verified: `catalog loaded: 0 entries (source: empty)` with the WARN ladder; /resolve/candidates HTTP 200; voice "play more or less" served via Tier 3. NB for the 8.1 re-run: host `/etc/hosts` and iptables/ip6tables REJECT rules do NOT block the container (aardvark DNS + netavark nft chains bypass both) — block by setting `RADIOBOX_PODCAST_DIRECTORY_URL` to a dead endpoint in `/etc/radiobox/resolver.env` instead, then remove it)

## 8. Snapshot persistence wiring (deployment — deferred, needs from-scratch test)

- [x] 8.1 Make the snapshot survive a restart (mirrors the `bbc-storage-state.json` pattern): set `RADIOBOX_CATALOG_SNAPSHOT_PATH` in `resolver.env.j2`, add a `Volume=/var/lib/radiobox/catalog-snapshot.json:/app/catalog-snapshot.json:Z` bind-mount to `radiobox-resolver.container.j2` (and the satellite quadlet), and an Ansible ensure-file task so podman mounts a file not a directory. Validate with `make test-from-scratch-deployment` (new persistent mount). Then re-run task 7.5 expecting `source: snapshot` with the full entry count. (2026-07-07: done — seed file is EMPTY, not `{"podcasts":[]}`, so a never-written snapshot parses as absent and reports `source: empty`. From-scratch gate green after fixing pre-existing probe ZW4, which only accepted the BBC pause envelope: on a null-audio virgin host the kitchen sink doesn't exist, so the effective zone is legitimately living_room and /listening/start returns the zone-branch envelope without `state` — the probe now accepts all four branch shapes and reports the actual payload on failure. 7.5 re-run on the VM: blocked restart → `catalog loaded: 1008 entries (source: snapshot)`, HTTP 200 serving; snapshot file 674 KB at /var/lib/radiobox/catalog-snapshot.json.)
