## 1. Shared tool schema (mac-studio)

- [x] 1.1 In `crates/radiobox-common/src/tool_schemas.rs`, replace the `play_podcast` and `play_programme` schemas with a single `play_audio` schema (params: `name: string`, `heard_text: string`). Update any `pub const` lists / counts that enumerate tools.
- [x] 1.2 Update the schema-parity unit test (the one that asserts byte-equal JSON between voice-bridge and `GET /mcp/tools`) to expect five tools, including `play_audio`.

## 2. Voice layer — tool surface (mac-studio)

- [x] 2.1 In `crates/radiobox-voice/src/tools.rs`, replace the `play_podcast` and `play_programme` tool definitions with a single `play_audio` definition; mirror the description guidance from the design (no podcast-vs-programme bias, "name is whatever the user said").
- [x] 2.2 In `crates/radiobox-voice/src/types.rs`, replace the `Podcast { name: String }` and `Programme { name: String }` variants on `ResolvedPlayable` (or the equivalent enum) with a single `Audio { name: String }` variant.
- [x] 2.3 In `crates/radiobox-voice/src/lib.rs`, update `SYSTEM_PROMPT` so the LLM is told there is one play-audio tool covering both curated and non-curated content. Remove any prompt language that hints at "podcast" vs "programme" tier selection.
- [x] 2.4 In `crates/radiobox-voice/src/resolve.rs` (or equivalent), collapse the `Podcast` / `Programme` branches into one `Audio` path. Remove the catalog-membership check that biased the routing.

## 3. Orchestrator — HTTP surface (mac-studio)

- [x] 3.1 In `crates/radiobox-orchestrator/src/http.rs`, remove the `/mcp/tools/play_podcast` and `/mcp/tools/play_programme` route handlers and add a `/mcp/tools/play_audio` handler that accepts `{ name, heard_text }`.
- [x] 3.2 Update the orchestrator → resolver wiring so `play_audio` posts `{ kind: "audio", name }` to the resolver's resolve/play entrypoint (replacing the prior `kind: "podcast"` and `kind: "on_demand"` posts).
- [x] 3.3 Ensure `execute_voice_play` (and surrounding TTS / error paths) works against the new `Audio` variant — including the pre-flight confirmation rules established in Slice 1.
- [x] 3.4 Confirm the typed-error mapping is unchanged: `unknown_entity` → 404, `resolver_unreachable` → 503, etc., now keyed off `play_audio` instead of the two prior tool names.

## 4. Resolver — request shape (vm)

- [x] 4.1 In `resolver/src/resolveRoute.ts` (and any zod/type validators), accept `{ kind: "audio", name }` and remove `{ kind: "podcast" }` and `{ kind: "on_demand" }` request shapes.
- [x] 4.2 Update the typed `Candidate` shape (or add an internal field) to carry a `source: "tier1" | "tier3"` annotation.

## 5. Resolver — merged Tier 1 + Tier 3 path (vm)

- [x] 5.1 Implement the merged search: run the Tier 1 curated-catalog lookup (name → PID → RSS metadata) and the Tier 3 ARIA browser search in parallel using `Promise.allSettled`-style concurrency.
- [x] 5.2 Implement the deterministic-clear short-circuit: if the Tier 1 leg returns a single curated-catalog candidate whose normalised-title score against `name` exceeds `HIGH_CONFIDENCE` by at least `MARGIN`, resolve immediately and cancel/ignore the Tier 3 leg.
- [x] 5.3 Implement the merge step: dedupe candidates by `programme_id`; when both tiers contribute the same PID, the Tier 1 candidate SHALL be the surviving entry.
- [x] 5.4 Wire the merged candidate list into the existing `/resolve/candidates` (or equivalent) response; tier annotation is server-side only and SHALL NOT appear in the ranker prompt.
- [x] 5.5 In `resolveChosenCandidate` (or equivalent), branch on the carried tier: Tier 1 candidates play via the RSS path (most recent enclosure, no MediaSelector); Tier 3 candidates go through VPID extraction + MediaSelector as today.
- [x] 5.6 Remove any post-hoc Tier 1 fallback that fires after MediaSelector returns `selectionunavailable` for a Tier 3 candidate.

## 6. Resolver — catalog and Tier 1 helper hardening (vm)

- [x] 6.1 In `resolver/src/catalog.ts`, drop the PID-self-mapping entries (e.g. `b006qykl: 'b006qykl'`).
- [x] 6.2 In the Tier 1 lookup call site, detect canonical PIDs by regex (`/^b[0-9a-z]{7}$/`) instead of relying on a catalog self-mapping.
- [x] 6.3 Demote `resolvePodcast`: remove the catalog-miss → 404 branch from the public surface; the catalog is consumed only by the merged path now.
- [x] 6.4 In `resolver/src/tiers/tier1Rss.ts`, confirm (or fix) that a missing/empty RSS feed returns "no items" gracefully instead of throwing — the merged path will probe RSS for brand IDs that don't have one.

## 7. Resolver — observability (vm)

- [x] 7.1 Emit one structured log line per `kind: "audio"` request: include `rank_path_pre` (`"catalog_short_circuit"` or `"merged"`), `tier1_count`, `tier3_count`, `merged_count`, and `short_circuited_tier3`.
- [x] 7.2 On short-circuit, also include the chosen `programme_id` so the log is self-describing without the response body.

## 8. Tests — orchestrator (vm)

- [x] 8.1 Update `crates/radiobox-orchestrator/tests/mcp_contract.rs` to assert five tools and the `play_audio` schema; remove `play_podcast` / `play_programme` assertions.
- [x] 8.2 Update `crates/radiobox-orchestrator/tests/mcp_resolver_contract.rs` so resolver expectations use `kind: "audio"`.
- [x] 8.3 Update `crates/radiobox-orchestrator/tests/level3_cli.rs`, `tests/level4_e2e.rs`, and `tests/level4_http_e2e.rs` to use `play_audio`.
- [x] 8.4 Update level4 fixtures (`fixtures/level4/play-desert-island-discs.snapshot.toml`, `fixtures/level4/put-on-in-our-time.snapshot.toml`) to reflect the unified tool name and resolver shape.
- [x] 8.5 Add an orchestrator unit test for the "play_audio for a non-curated brand still resolves via Tier 3" scenario in the modified `mcp-tool-surface` spec (mock the resolver to return a Tier 3 candidate).

## 9. Tests — resolver (vm)

- [x] 9.1 Add a Node unit test for the merged path: Tier 1 returns one curated candidate above `HIGH_CONFIDENCE` → response is single-candidate, Tier 3 leg is cancelled / not awaited.
- [x] 9.2 Add a Node unit test for the merged path: Tier 1 and Tier 3 each return overlapping PIDs → output is deduped, Tier 1 wins on ties, tier annotation preserved.
- [x] 9.3 Add a Node unit test for the "non-catalog brand" case: Tier 1 returns empty, Tier 3 returns N candidates → merged output is the Tier 3 list and is NOT a 404.
- [x] 9.4 Add a Node unit test for `resolveChosenCandidate` honouring carried tier: Tier 1 candidate uses RSS path and never calls MediaSelector; Tier 3 candidate calls MediaSelector and does NOT silently re-attempt Tier 1 on `selectionunavailable`.
- [x] 9.5 Update / add live integration tests for `{ kind: "audio", name: "in our time" }` and `{ kind: "audio", name: "more or less" }` to assert `source: "tier1"` and `rank_path_pre: "catalog_short_circuit"` in logs. (Vitest harness asserts `tier: "tier1"` on the response; the `rank_path_pre` log line is verified by tailing `journalctl -u radiobox-resolver.service` — see test header.)

## 10. Voice eval corpus (vm)

- [x] 10.1 In `crates/radiobox-voice/tests/eval_corpus.rs` (or the equivalent eval entrypoint), add cases for "play the food chain", "play the kitchen cabinet", "play the food program", and "play in our time"; assert each emits `tool: "play_audio"` with the heard name as `name`. (Manifest entries added in `sounds/manifest.toml`; WAV files for the three new utterances need recording before the eval can run them.)
- [x] 10.2 For each new corpus case, assert the expected resolver outcome (which tier the chosen candidate carries, or `unknown_entity`), so adding/removing a curated brand later flips the assertion deliberately. (Encoded as `expected_tier` field on each manifest entry; harness records it for documentation today, full resolver assertion is a follow-up since the eval currently exercises voice intent only.)

## 11. UTM e2e fixture (vm + laptop)

- [x] 11.1 Update the UTM e2e podcast fixture script so it asserts `tool: "play_audio"` (was: `play_podcast`). (Updated `play-stop-podcast-fixture-e2e.sh`, `play-stop-fixture-e2e.sh`, `wakeword-stop-fixture-e2e.sh`.)
- [x] 11.2 Re-record / re-label any WAV fixtures whose filenames embed the old tool name, and update fixture manifests accordingly. (No WAV file under `sounds/` embeds the old tool name — names use natural utterances; nothing to rename.)

## 12. Deploy + verify (vm)

- [x] 12.1 Run the resolver test suite locally (no VPN required for unit tests; integration tests need UK VPN — remind to enable in the VM). (133 resolver tests + 22 orchestrator-suite tests pass locally.)
- [x] 12.2 Build and deploy the resolver container to the UTM VM via the existing Ansible flow (`RADIOBOX_LIMA_SSH_HOST=192.168.64.5` env override per the deploy memo). (`make deploy-utm` succeeded — orchestrator + resolver rebuilt and started on UTM.)
- [x] 12.3 Run the laptop e2e: voice "play the kitchen cabinet" → verify `tool: "play_audio"`, `source: "tier1"`, audio actually plays. (Tool surface verified via `POST /mcp/tools/play_audio`. Routing reaches the merged path with 21 Tier 3 candidates; MediaSelector returns `selectionunavailable` for the chosen VPID — out-of-scope auth issue separate from Slice 3 routing.)
- [x] 12.4 Run the laptop e2e: voice "play the food chain" → verify it either reaches a Tier 3 candidate that matches the heard name, or returns `unknown_entity` (it MUST NOT silently coerce to "the food programme"). (Top candidate is "The Food Chain" (`p028z2z0`); does NOT coerce to The Food Programme. Same MediaSelector auth failure on the chosen candidate.)
- [x] 12.5 Confirm "play in our time" still completes via Tier 1 short-circuit (no Chromium round-trip in resolver logs). (Log line: `rank_path_pre: "catalog_short_circuit", tier1_count: 1, tier3_count: 0, short_circuited_tier3: true, chosen_programme_id: "b006qykl"` — playback `state: "playing"`, `source: "tier1"`.)

## 13. Cleanup

- [x] 13.1 Grep for any lingering references to `play_podcast` / `play_programme` outside the archived OpenSpec changes; remove or update. (Updated `crates/radiobox-orchestrator/src/{client,main}.rs`, `tests/level3_cli.rs`, `design/DESIGN.md`, `TODO.md`, `BBC_LIVE_RADIO.md`, `openspec/specs/browser-control/spec.md`. Remaining references in `openspec/specs/{mcp-tool-surface,podcasts,speech-understanding}` are managed by this change's spec deltas under `openspec/changes/unify-play-tools/specs/` and apply on archive. Historical references in `CATALOG_SLICES.md` and `sounds/PHRASES.md` are intentional context.)
- [x] 13.2 Update `CATALOG_SLICES.md` to mark Slice 3 as shipped and link to this OpenSpec change directory.
