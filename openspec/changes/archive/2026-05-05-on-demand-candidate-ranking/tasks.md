## 1. Capture ARIA fixtures (vm)

- [x] 1.1 With the dev VM's UK VPN up, drive the resolver `POST /search` endpoint against `PM`, `food programme`, `today`, `the archers`, `desert island discs` and save each ARIA snapshot YAML to `resolver/tests/unit/fixtures/search-<query>.yaml`
- [x] 1.2 Document fixture provenance (date captured, BBC search URL, query used) in `resolver/tests/unit/fixtures/README.md` so future drift is debuggable

## 2. Resolver candidate extractor (vm)

- [x] 2.1 Add `parseSearchCandidates(snapshot: string): Candidate[]` to `resolver/src/resolver.ts` that parses the ARIA YAML and returns `{ programme_id, title, href }[]`, dropping non-audio results
- [x] 2.2 Replace `findFirstAudioResult` with a new `searchCandidates(page, query)` that navigates + login-redirect-handles + snapshots + parses, returning the candidate list (no scoring, no first-pick logic)
- [x] 2.3 Refactor `resolveOnDemand(page, query)` so it accepts an explicit chosen candidate (or query + candidates) rather than running the search itself; VPID extraction logic stays unchanged
- [x] 2.4 Unit tests: candidate extraction over each captured fixture asserts the expected `[{ programme_id, title }]` set (`resolver/tests/unit/resolver.test.ts`)
- [x] 2.5 Ensure `npm test` in `resolver/` is green; no CSS selector remains in the search path (grep for `a[href*="/sounds/play/"]`)

## 3. Resolver route plumbing (vm)

- [x] 3.1 Extend `resolver/src/resolveRoute.ts` with a candidate-returning endpoint shape used by the orchestrator (e.g. `POST /resolve { kind: "on_demand", name, mode: "candidates" }` or a dedicated `/search/candidates`); document the chosen shape in `design.md` if it differs from the proposal
- [x] 3.2 Keep the existing single-call `POST /resolve { kind: "on_demand", name }` working: internally calls `searchCandidates` then picks the highest-scoring candidate by deterministic title-overlap and resolves its VPID. No external schema change.
- [x] 3.3 Add a deterministic title-scoring helper in TS for the wrapper path (`scoreTitle(query, title): number`); a thin first cut — the heavyweight scoring lives orchestrator-side
- [x] 3.4 Route-level test: candidate-returning shape returns the expected fixtures without driving a real browser (mock `getPage`)

## 4. Orchestrator scoring + ranker (vm)

- [x] 4.1 Add a `ranking` module to `crates/radiobox-orchestrator/src/` (or `crates/radiobox-voice/` if that's a cleaner home) with: `normalize(s: &str)`, `score(query: &str, title: &str) -> f32`, `select(candidates: &[Candidate], query: &str, thresholds: Thresholds) -> RankDecision`
- [x] 4.2 Define `RankDecision` enum: `DeterministicClear`, `LlmNeeded`, `LowConfidence`. `select` returns `DeterministicClear` only when one candidate exceeds `HIGH_CONFIDENCE` and beats next by `MARGIN`
- [x] 4.3 Unit tests for `normalize` and `score` covering: identical-after-normalisation, "the X" vs "X", multi-word fuzzy, single-token short query (`pm`)
- [x] 4.4 Add a thin Ollama "rank candidates" call in `crates/radiobox-voice/src/ollama.rs` (or a new sibling module) that takes `(query, [candidate_titles])` and returns `Result<Option<usize>>` over `gemma4:e4b`. Reuses existing `OLLAMA_BASE_URL` config; uses JSON-output mode; treats malformed responses as `Ok(None)`
- [x] 4.5 Unit tests for the ranker call against a mocked Ollama (extend the existing `spawn_ollama_stub` pattern in `crates/radiobox-orchestrator/tests/`): valid-index, null-index, malformed-JSON, transport-error

## 5. Wire ranker into the on-demand voice/MCP path (vm)

- [x] 5.1 In the on-demand branches of `crates/radiobox-orchestrator/src/http.rs` (voice `Programme(_)` path and MCP `play_programme`), call the resolver's candidate-returning endpoint, run `ranking::select`, and based on the decision either pick deterministically, call the Ollama ranker, or return `unknown_entity`
- [x] 5.2 Implement the Ollama-unreachable fallback: on transport error from the ranker call, fall back to the highest-scoring deterministic candidate above `MIN_PLAUSIBLE` (or `unknown_entity` if none qualify)
- [x] 5.3 After candidate selection, post the chosen candidate (or its programme_id) to the resolver to complete the VPID + Tier 2 stream resolution
- [x] 5.4 Structured logging: emit one log line per on-demand resolve with `rank_path`, `chosen_programme_id`, `chosen_title`, top deterministic score, and (where applicable) LLM `reason`. Use the existing tracing fields convention
- [x] 5.5 Gate the new path behind `RADIOBOX_ON_DEMAND_RANKING` env var (default `off` in production, `on` in dev VM); when off, behave as today (single-call `POST /resolve`)

## 6. Integration tests (vm)

- [x] 6.1 Extend `crates/radiobox-orchestrator/tests/level4_http_e2e.rs` with cases driven by stubbed resolver candidate responses + stubbed Ollama: clear-match (no LLM call), ambiguous-resolved-by-LLM, ambiguous-resolved-as-none → 404, Ollama-unreachable → deterministic fallback, low-confidence (no candidate above `MIN_PLAUSIBLE`) → 404
- [x] 6.2 Verify the rank decision is logged for each case (capture tracing output via `tracing-subscriber` test layer)
- [x] 6.3 Extend `crates/radiobox-voice/tests/eval_corpus.rs` with an ambiguous-query set covering `PM`, `today`, `food programme` (gated by `#[ignore]` like the existing corpus tests since they need real Ollama)

## 7. Documentation (vm)

- [x] 7.1 Update `design/DESIGN.md` Tier 3 row in the "Content tiers" table to describe candidate extraction + orchestrator-side ranking, replacing the current "Extracts a VPID" prose
- [x] 7.2 Update the "Why the accessibility tree for Tier 3" paragraph in `design/DESIGN.md` to reference the candidate-ranking call as the concrete cash-in of "compact enough to pass to a local LLM for novel cases"
- [x] 7.3 Add a "Programme — search and rank" sequence diagram to `design/sequence-diagrams.md` showing: orchestrator → resolver (candidates), orchestrator → Ollama (rank, only when ambiguous), orchestrator → resolver (resolve chosen), with the success branch and the `unknown_entity` (low-confidence / llm-none) branch
- [x] 7.4 Add a note to `design/DESIGN.md` (under Network isolation or the resolver-contract section) that candidate ranking happens in root netns and never crosses into `bbc` — no LLM traffic egresses through the VPN
- [x] 7.5 Update `CATALOG_SLICES.md` Slice 2 with a link to this OpenSpec change and strike the half-finished Piper-during-LLM line (out of scope) and the orchestrator-vs-resolver ambiguity now that it's settled

## 8. Rollout (vm)

- [ ] 8.1 With the env flag on, exercise the new path against the dev VM with the UK VPN up: walk through `play PM`, `play food programme`, `play in our time`, `play definitely-not-a-show` and confirm log decisions match expectations
- [ ] 8.2 Run the existing satellite/orchestrator integration test scripts (`deploy/satellite/tests/`) to confirm no regression on the live-radio and podcast paths
- [ ] 8.3 Once stable, switch the deploy default to `RADIOBOX_ON_DEMAND_RANKING=on` and remove the flag in a follow-up cleanup

## 9. Refactor (follow-up)

- [ ] 9.1 Refactor `crates/radiobox-orchestrator/src/http.rs` — split the ranking path (`execute_ranked_on_demand` and related helpers) into a dedicated module (e.g. `src/on_demand.rs`) to reduce file size
