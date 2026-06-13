## 1. Resolver — episode-aware candidate titles (TDD) [vm]

- [x] 1.1 Add a unit-test fixture capturing the real BBC Sounds search-results ARIA snapshot for `Ten Years After Brexit 1. The Economy` (the `main`-region shape recorded in `design.md` Context, incl. brand `m002y10k`, episode `m002xjkx`, "More episodes" `m00249zx`, episode `m002xjr4`). Note: the `[data-testid="search-results"]`/`[role="list"]` selectors returned 0 in production — the fixture MUST be the `main` snapshot, not an idealised list.
- [x] 1.2 Write a FAILING test for `parseSearchCandidates`: for `/sounds/play/m002xjkx` the candidate `title` includes "Ten Years After Brexit" and "1. The Economy"; for `/sounds/brand/m002y10k` the title stays "Politically"; the "More episodes" affordance does not pollute a candidate title.
- [x] 1.3 Extend the block-form parse in `resolver/src/resolver/vpidExtraction.ts` to read each link's child `text`/`paragraph` nodes and compose an episode-aware `title` (brand + season + episode) for `/sounds/play/` and `/sounds/series/` links, replacing the `title.split(',')[0]` brand-only behaviour. Exclude the date·duration paragraph (regex `\d{1,2} \w{3} \d{4}.*min`); exclude the trailing description paragraph. Keep brand-only titles for `/sounds/brand/` links.
- [x] 1.4 Fall back to the brand/accessible-name title when a link exposes no child paragraphs (DOM-drift safety). Added tests locking the heuristic against (a) real brand-only cards (`b006qnmr`) and (b) a real single-episode-no-season card (`b01b8yy0`) in the existing desert-island fixture, plus the inline DOM-drift case — preferring real fixtures over synthetic ones.
- [x] 1.5 Make tests pass; run the resolver vitest suite green (386 passed, 21 skipped).

## 2. Orchestrator — LLM-arbitrated ranking, no hard gate (TDD) [mac-studio]

- [x] 2.1 FAILING tests in `ranking.rs`: full-set-to-LLM-when-nothing-plausible (`below_min_plausible:true`), empty→`LowConfidence`, clear winner→`DeterministicClear`, plausible subset (`below_min_plausible:false`).
- [x] 2.2 Changed `select()`: `LowConfidence` only for empty list. `RankDecision::LlmNeeded` is now a struct variant `{ indices, below_min_plausible }`; full index set + `below_min_plausible:true` when nothing clears the floor; plausible subset + `false` otherwise. `DeterministicClear` preserved.
- [x] 2.3 `on_demand.rs` rank-path logging: `low_confidence` reserved for empty list; `llm_ranked` carries `below_min_plausible`; new `fallback_low_confidence` path. Extracted a pure `classify_llm_outcome` policy as the single source of truth for rank_path + fallback decision.
- [x] 2.4 Unit-tested `classify_llm_outcome` (all four ranker-result × plausibility combos) — Ollama-unreachable + ≥1 plausible → `fallback_deterministic` (plays subset[0]); Ollama-unreachable + nothing plausible → `fallback_low_confidence` refuse, never blind-play. Also covered end-to-end in `level4_http_e2e.rs` (`ranking_ollama_unreachable_falls_back_to_deterministic`).
- [x] 2.5 Reinforced `SYSTEM_PROMPT` in `ranker.rs`: explicit "return null if none genuinely match; a wrong programme is worse than none". Tier annotations remain out of the prompt.

## 3. Integration / regression [mac-studio]

- [x] 3.1 Regression guards at two levels: (a) unit test in `ranking.rs` (`ten_years_after_brexit_regression_no_longer_refused`) — the four episode-aware candidates → `DeterministicClear(m002xjkx)`, never `LowConfidence`; (b) HTTP e2e in `level4_http_e2e.rs` using the existing `/resolve/candidates` mock-resolver harness: `ranking_episode_aware_titles_pick_correct_episode` (deterministic, asserts `chosen_programme_id=m002xjkx`), `ranking_below_floor_reaches_llm_and_plays` (brand-only titles → LLM rescue), and `ranking_empty_candidate_list_returns_404` (the new `low_confidence` meaning).
- [x] 3.2 `mcp_resolver_contract.rs` pins only its own mock envelope titles ("Dummy"/"Radio 4"), not parser output — unaffected. The `/resolve/candidates` path lives in `level4_http_e2e.rs`; all 9 ranking e2e tests pass under the new logic (the old `ranking_low_confidence_returns_404` was re-scoped to `ranking_below_floor_with_llm_declining_returns_404`).

## 4. Build, deploy, validate

- [~] 4.1 `make test-local` blocked by a local env gap: the untouched `radiobox-asr-server`/`-client` crates need `protoc` (not installed; `brew install protobuf`). All crates this change touches pass directly: resolver vitest 390 passed; `cargo test -p radiobox-orchestrator -p radiobox-voice --test-threads=1` all green (orchestrator compiles without protoc, so it does not transitively need it). Re-run `make test-local` after installing protobuf for the full offline gate.
- [ ] 4.2 `make test-all` (local + UTM) — operator-gated (needs the UTM VM). Value/logic change to existing units — `update.yml` re-applies; no from-scratch deployment.
- [ ] 4.3 Deploy: `make update-pi`; then `make verify-pi` (all containers healthy) — operator-gated (physical Pi).
- [ ] 4.4 Live replay: send `play Ten Years After Brexit 1. The Economy` to the WhatsApp control group → expect a ▶️ reaction and `m002xjkx` playing; confirm the orchestrator log shows `rank_path: deterministic_clear|llm_ranked`, not `low_confidence`, and `dispatched=true`. Also sanity-check the `llm_none` rate isn't elevated (the reinforced "worse than none" prompt). Operator-gated (physical Pi + live WhatsApp).
- [ ] 4.5 If `RADIOBOX_RANK_MIN_PLAUSIBLE=0` was applied as an interim field stopgap, revert it to the default once the code fix is deployed — operator step.

## 5. Docs

- [x] 5.1 Updated the delta spec to also MODIFY the "Fallback behaviour" requirement: its "Low-confidence on-demand match" scenario previously said "no candidate above MIN_PLAUSIBLE → 404", which now contradicts the change. Rewrote it so a populated below-floor set goes to the LLM (not refused), and enumerated all live `rank_path` values (`low_confidence` reserved for empty, `llm_none`, `llm_invalid`, `fallback_low_confidence`). `latency-observability` spec carries no `rank_path` enumeration, so no edit needed there. Code now also satisfies the pre-existing spec obligations the critic flagged: `deterministic_clear` logs `score`, `llm_ranked` logs the model's `reason` (`RankResult::Picked { reason }`), and `llm_invalid` is genuinely emitted (`RankResult::Invalid`).
