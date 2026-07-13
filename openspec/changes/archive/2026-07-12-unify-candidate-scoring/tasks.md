# Tasks: unify-candidate-scoring

## 1. Resolver: one canonical scorer (TDD)

- [x] 1.1 Failing regression first: "the fit programme" over a catalog fixture
      containing "FIT ज़िंदगी" must NOT short-circuit and must land in the
      merged set below `HIGH_CONFIDENCE`
      (`resolver/tests/unit/mergedSearch.test.ts` alongside the existing
      "today" vs "Farming Today" case)
- [x] 1.2 Make `normalizeForScore` Unicode-aware (tokenise on Unicode
      alphanumerics, matching the Rust `normalize` behaviour) so non-Latin
      title tokens survive and count against reverse coverage
- [x] 1.3 Make `scoreTitle` symmetric everywhere —
      `min(coverage-of-query, coverage-of-title)` — and use it for the Tier 1
      pass, the short-circuit gate, and the `mergeAndDedupe` sort (drop the
      0.99 recall cap / gate-only symmetric wrapper)
- [x] 1.4 Single-token guard: a query normalising to one token caps below
      `HIGH_CONFIDENCE` against multi-token titles; "pm" → "PM"
      (single-token title) still scores 1.0 and short-circuits
- [x] 1.5 Collapse the three duplicated stop-word lists
      (`candidatePick.ts`, `directory.ts`, `ranking.rs`) into one resolver
      definition; keep the phonetic precompute in `directory.ts` consuming it
- [x] 1.6 Existing invariants stay green: "today" vs "Farming Today" blocked;
      duplicate-title freshness tie-break; phonetic "moral less" →
      More or Less lands in the merged (non-auto-play) band;
      `POST /resolve { kind: "on_demand" }` debug path reuses the same scorer

## 2. Contract + orchestrator rewire (TDD)

- [x] 2.1 `POST /resolve/candidates` response gains `score` per candidate;
      schema/contract test asserts it is present, in [0, 1], and computed by
      the canonical scorer
- [x] 2.2 Orchestrator candidate DTO
      (`crates/radiobox-orchestrator/src/resolve/candidates.rs`) gains
      `score`; `select()` (`ranking.rs`) consumes payload scores for
      `deterministic_clear` / `min_plausible` / `margin` decisions
- [x] 2.3 Delete the orchestrator's `score`/`normalize` and their stop-word
      list; re-express the "Ten Years After Brexit" regression and the other
      `ranking.rs` unit tests against resolver-provided scores (thresholds
      and env overrides keep current semantics)
- [x] 2.4 Level-4 HTTP e2e: stubbed resolver responses carry `score`; assert
      the orchestrator never recomputes (e.g. a deliberately "wrong" stub
      score drives the decision)

## 3. Verify

- [x] 3.1 `make test-local`
- [x] 3.2 `make test-all` (Fusion VM), including a live "play the fit
      programme"-shaped resolve if the VM catalog fixture supports it
- [x] 3.3 `graphify update .`
- [x] 3.4 Archive this change and delete
      `.scratch/on-demand-search-accuracy/03-unify-scoring-close-loopholes.md`
