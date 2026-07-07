# Design — catalog from the BBC podcast directory

## Decisions

### D1: One directory GET, no per-entry RSS warming

`warm-catalog-yaml` fetched RSS per entry because the YAML carried only PIDs and the brand title had to be learned from the feed. The directory carries the title (plus feed URL, network, last-publish date) inline, so with ~1,000 entries the per-entry warm is both unaffordable and unnecessary. Verified before this design: the cached `latest_episode_vpid` / `latest_episode_title` fields are referenced only inside `refresher.ts`; the play path (`tiers/tier1Rss.ts::resolvePodcast`) fetches and parses the RSS itself at play time. Dropping the warm changes no play-time behaviour.

### D2: Startup still awaits the catalog, but it's one request

Keep the existing contract (catalog populated before the HTTP listener binds) because it's one ~675 KB GET with a 10 s timeout, not a fan-out. Order: try network → on failure, load the disk snapshot → on neither, WARN once and start empty. An empty catalog degrades to today's behaviour for non-curated names (Tier 3 serves everything), so startup must never fail on catalog grounds — deliberately weaker than the old "malformed YAML fails startup" rule, which guarded operator typos that no longer exist.

### D3: Snapshot persistence is best-effort

Write the last good directory JSON to `RADIOBOX_CATALOG_SNAPSHOT_PATH` (default: alongside the resolver's working dir, i.e. `/app/catalog-snapshot.json` under the container `WORKDIR`).

**Correction (post-implementation review):** the original framing here — "protects against a restart but not a rebuild" — was wrong for the actual Quadlet deployment. The resolver unit runs `ExecStartPre=-/usr/bin/podman rm -f radiobox-resolver` on **every** start (deploy, crash-restart via `Restart=on-failure`, health-triggered kill), which destroys the container's writable layer each time. `/app/catalog-snapshot.json` is not covered by any `Volume=` mount, so with the default path there is **no daylight between "restart" and "rebuild"**: any resolver restart while `bbc.co.uk` is unreachable starts from an **empty** catalog, not the snapshot. As shipped, the snapshot only protects within a single container lifetime — which is exactly when the in-memory catalog already exists — so it provides no cross-restart value on the real target.

This is deemed acceptable for now because the degraded mode is **Tier 3 serving everything (slower), not an outage**: an empty catalog only removes the fast-path short-circuit; the merged path still resolves every name via Tier 3, and the next successful daily/`>24h` fetch repopulates the catalog. The proposal's stated failure posture ("no snapshot → one WARN → empty catalog → Tier 3 serves everything") already covers this.

**Follow-up SHIPPED as task 8.1 (2026-07-07, commit e8c7a41)** — the Correction
above no longer describes reality. The `bbc-storage-state.json` pattern is
mirrored exactly: `RADIOBOX_CATALOG_SNAPSHOT_PATH=/app/catalog-snapshot.json`
in `resolver.env.j2`, `Volume=/var/lib/radiobox/catalog-snapshot.json:/app/catalog-snapshot.json:Z`
in `radiobox-resolver.container.j2` and the satellite quadlet, and
`env_rendering` seed tasks so podman bind-mounts a file, not a directory. The
seed is an EMPTY file (not `{"podcasts":[]}`) so a never-written snapshot
fails JSON parse and honestly reports `source: empty` rather than a fake
0-entry snapshot. Validated with `make test-from-scratch-deployment` plus a
blocked-restart on both the Fusion VM and the Pi: `catalog loaded: 1008
entries (source: snapshot)`. A restart while `bbc.co.uk` is unreachable now
DOES load the last good directory fetch; the empty-catalog degraded mode
remains only for a first boot that loses the network race (covered by the
refresher's fast retry-when-degraded). This also resolves open question #2
below.

Note on write semantics: `writeSnapshot` deliberately overwrites in place
(`writeFileSync`), NOT write-temp-then-rename — with a single-FILE bind mount
the mount is bound to the inode, so an atomic rename would swap the inode and
silently detach the container's view from the host file. A torn in-place write
is graceful: parse fails → `source: empty` → Tier 3 serves everything until
the next fetch.

### D4: Refresh cadence — daily, on the existing scheduler

The refresher's 1-hour `setInterval` stays; the directory fetch runs on ticks where the snapshot is older than 24 h. `lastPublishDate` freshness matters at day granularity (it only breaks duplicate-title ties); show additions/removals are rarer still. A failed tick keeps the current catalog and retries next tick, same posture as today.

### D5: Duplicate-title tie-break

3 duplicate titles exist (World Business Report, More or Less, From Our Own Correspondent — Radio 4 vs World Service editions). On a score tie, prefer the entry with the most recent `last_publish_date`. No `networkId` bias: simpler, and the fresher edition is the one the household most plausibly wants. Low stakes either way; the scenario pins the rule so it's deterministic.

### D6: Phonetic pass feeds the merged set, never the short-circuit

Double Metaphone runs only when the token-overlap pass produces no `HIGH_CONFIDENCE` winner. Encode each directory title (precomputed at fetch time) and the heard name; a phonetic hit yields a candidate capped below `HIGH_CONFIDENCE` (reuse the existing 0.99-cap convention — cap phonetic at, e.g., `HIGH_CONFIDENCE - 0.05`) so it can win in the merged ranker but can never bypass it. Auto-playing on sound-alike alone is exactly the wrong-show failure the journey map flagged; a "did you mean" dialogue over this band is a follow-on that needs the clarification-window work.

**As built (divergence from the cap-score sketch above):** `Candidate` carries no numeric score, so the "below `HIGH_CONFIDENCE`" cap is achieved *structurally* rather than by an artificial score. The phonetic pass returns the nearest entry as an ordinary candidate carrying its real title; because the phonetic branch only runs after no title reached `HIGH_CONFIDENCE` by token overlap, the merged ranker's own `scoreTitle` re-scoring of that candidate is guaranteed to land below the threshold — so it can never short-circuit. This is simpler than threading a synthetic score through the `Candidate` shape and makes the invariant a property of control flow, not a magic number.

**Match rule + false-positive gate:** a phonetic hit requires Levenshtein distance ≤ 1 between the `[primary, secondary]` metaphone codes, *and* both codes must be ≥ 4 chars (`MIN_PHONETIC_CODE_LEN`). The length gate is load-bearing: "pm", "pam", "pom" all encode to the 2-char `PM` (a real Radio 4 show), so a flat distance-1 rule over short codes would mint junk candidates. Offline audit over the real 1,009-title directory (2026-07): the ≥4-char gate excludes 10.9% of titles from the phonetic pass, and 14.3% of the remainder still have ≥1 distance-≤1 collision to a differently-titled show — acceptable because a colliding phonetic candidate scores low by token overlap and only surfaces in the merged set (never auto-plays via short-circuit). Tightening this band (length-scaled distance, or the deferred confirm-the-guess dialogue) is the follow-on.

### D7: `podcasts.yaml` is deleted, not kept as an override

All four current pins are in the directory. Keeping a parallel pin mechanism nobody uses is drift risk (that's how the pre-YAML dual catalogs rotted). If a wanted show ever leaves the directory, reintroducing a pin list is a small, well-understood change.

## New dependency

- `double-metaphone` (npm) — pure JS, no native build, ~2 kB. Precompute encodings once per directory fetch, not per query.

## Open questions

1. **Does the directory ever drop archive shows?** `liveItems` and `launchDate` suggest curation churn. Mitigation if observed: union the new fetch with previously seen entries (tombstone after N days missing). Not built pre-emptively.
2. **Snapshot path persistence** — see D3; revisit if a resolver data volume appears for other reasons.

## Affected code

- `resolver/src/catalog/directory.ts` (new), `resolver/src/catalog/refresher.ts`, `resolver/src/mergedSearch.ts`, `resolver/src/index.ts` bootstrap, `resolver/package.json`.
- Deleted: `resolver/podcasts.yaml` + loader, per-entry RSS warm, `latest_episode_*` fields.
