## Why

Today the voice LLM is asked to choose between two tools that are really the same intent at different latencies — `play_podcast` (Tier 1 RSS, curated catalog only) and `play_programme` (Tier 3 browser search, anything). It gets this wrong in both directions: short or generic queries skew toward `play_podcast` and over-match the curated catalog ("the food chain" → "the food programme"); even when the user forces `play_programme` with a ceremonial prefix, the resolver navigates to `/sounds/brand/<id>` for a VPID and hits MediaSelector `selectionunavailable` for brands that have a perfectly playable RSS feed. The TS catalog acts as a hard 404 gate, and two catalogs in two languages drift independently. All three symptoms have the same root cause: an artificial `podcast` vs `programme` split in the tool surface and the resolver.

This is the Phase 2 / Phase 3 follow-on to the on-demand candidate ranker (Slice 2 — `on-demand-candidate-ranking`) — once ranking is reliable, the dual-tool selection becomes the next-largest source of confident wrong answers. Tiers and deployment targets touched: Tier 1 (RSS, no VPN) and Tier 3 (browser, VPN) on the resolver service (Linux VM); voice tool surface and orchestrator HTTP handlers on the Mac Studio brain.

## What Changes

- **BREAKING (voice + MCP tool surface):** Replace `play_podcast` and `play_programme` with a single `play_audio(name, heard_text)` tool. The voice LLM no longer has to predict which catalog the user's request lives in.
- **Resolver:** Add a merged-search path that runs Tier 1 (curated catalog RSS lookup) and Tier 3 (ARIA browser search) in parallel, dedupes by `programme_id`, and returns a unified `Candidate[]` with a hidden tier annotation per candidate.
- **Resolver:** Short-circuit the merged path when Tier 1 returns a single deterministic-clear hit — preserves today's Chromium-free fast path for curated podcasts (e.g. "play in our time").
- **Resolver:** When the same `programme_id` appears via both tiers, prefer the Tier 1 entry — RSS plays without auth and avoids `selectionunavailable`. The chosen candidate carries its tier through to playback so `resolveChosenCandidate` honours it directly; no post-hoc Tier 1 fallback after a confident pick.
- **Resolver:** Demote `resolver/src/catalog.ts` from gate to optimisation. `resolvePodcast` no longer 404s on TS-catalog miss; the catalog is purely a fast-path PID hint. Drop the PID-self-mapping pass-through (`b006qykl: 'b006qykl'`) — canonical IDs are detected by regex if needed.
- **Resolver:** Confirm `tier1Rss.ts` returns "no items" gracefully on missing RSS feed (the merged path will probe for brand IDs that don't have one).
- **Orchestrator:** Collapse the dual `Podcast`/`Programme` resolve branches into one `Audio` path; voice → resolver wiring updated; ranker prompt unchanged (titles are titles, tier annotation hidden).
- **Logging:** Log when the curated catalog short-circuits vs. when the merged path runs, so we can see how often the catalog actually saves a Tier 3 round-trip — input for the future "catalog retirement" thread.
- **Eval corpus:** Extend `crates/radiobox-voice/tests/eval_corpus.rs` with cases like "play the food chain", "play the kitchen cabinet", "play the food program", "play in our time" — assert each reaches the ranker with the right candidate.
- **BREAKING (UTM e2e fixture):** The `play_podcast` fixture asserting `tool: "play_podcast"` migrates to assert `tool: "play_audio"`.

## Capabilities

### New Capabilities

_None._ The unified tool reuses existing capabilities; this change re-shapes their contracts rather than introducing a new user-facing surface.

### Modified Capabilities

- `mcp-tool-surface`: Replace `/mcp/tools/play_podcast` and `/mcp/tools/play_programme` with `/mcp/tools/play_audio`. Tool count drops from six to five. `GET /mcp/tools` schema list and the schema-parity assertion update accordingly.
- `speech-understanding`: The intent surface lists `play_audio` instead of `play_podcast` + `play_programme`. The "audio utterance requesting a podcast" scenario becomes an "audio utterance requesting on-demand audio" scenario producing `play_audio`.
- `content-resolution`: On-demand resolution gains a "merged Tier 1 + Tier 3 candidate list" scenario; Tier 1 RSS becomes the catalog optimisation rather than the gate; chosen candidate carries its tier through to playback.
- `podcasts`: Catalog membership is no longer a hard gate — the "unknown podcast name" scenario is replaced with a merged-path scenario that goes through Tier 3 when the curated catalog has no entry. The UTM e2e podcast fixture asserts the unified `play_audio` tool.

## Impact

- **Code:**
  - `crates/radiobox-voice/src/lib.rs` — `SYSTEM_PROMPT`, single-tool flow.
  - `crates/radiobox-voice/src/tools.rs`, `crates/radiobox-voice/src/types.rs`, `crates/radiobox-voice/src/eval.rs` — replace tool definitions and resolved-command variants.
  - `crates/radiobox-voice/src/resolve.rs` (or equivalent) — collapse `Podcast` / `Programme` branches into one `Audio` path.
  - `crates/radiobox-common/src/tool_schemas.rs` — drop two schemas, add `play_audio`.
  - `crates/radiobox-orchestrator/src/http.rs`, `src/main.rs`, `src/client.rs` — voice→resolver wiring and HTTP handler for the unified tool.
  - `resolver/src/resolveRoute.ts` — new merged-search path; `resolveChosenCandidate` honours carried tier.
  - `resolver/src/catalog.ts` — drop PID self-mapping, demote to optimisation.
  - `resolver/src/tiers/tier1Rss.ts` — confirm graceful "no items" on missing feed.
- **APIs / external surface:**
  - MCP HTTP: `/mcp/tools/play_podcast` and `/mcp/tools/play_programme` removed; `/mcp/tools/play_audio` added. Tool schema array length changes from 6 → 5.
  - Voice tool definitions sent to Gemma change shape.
  - Resolver `/resolve` accepts a new `kind: "audio"` (or equivalent unified) shape.
- **Tests / fixtures:**
  - Orchestrator: `tests/level3_cli.rs`, `tests/level4_e2e.rs`, `tests/level4_http_e2e.rs`, `tests/mcp_contract.rs`, `tests/mcp_resolver_contract.rs`, the `level4` snapshot fixtures (`play-desert-island-discs.snapshot.toml`, `put-on-in-our-time.snapshot.toml`).
  - Voice eval corpus additions for ambiguous-name cases.
  - UTM e2e fixture script asserting `tool: "play_audio"`.
- **Deployment:** Resolver container redeployed via Podman/Quadlet to the VM (Phase 3 deploy). VPN required for any test that exercises the Tier 3 leg of the merged path.
- **Dependencies:** None added/removed. Builds on Slice 2 (`on-demand-candidate-ranking`) — the merged candidate list flows into the existing ranker. Pre-production: no backward-compat shims for the removed tool names.
