# Ranker slice 3: one scorer, resolver-owned, with the single-token and Unicode loopholes closed

Status: promoted → openspec/changes/unify-candidate-scoring (2026-07-12; delete this file when that change archives)
Reported: 2026-07-12
Reporter: mazda (slice 3 of 4)

## What

On 2026-07-12 "play the fit programme" (almost certainly an ASR mishear of "the
food programme") auto-played **FIT ज़िंदगी**, a Hindi-language fitness show, via
`catalog_short_circuit` with score 1.0 — no tier 3, no LLM, no confirmation. The
user had to retry with "the bbc food programme". Two scoring defects compound,
plus a structural duplication that lets the layers disagree:

1. **Recall-only scoring + stop-word stripping collapses queries to one token.**
   `scoreTitle` (`resolver/src/resolver/candidatePick.ts:26`) measures the
   fraction of *query* tokens present in the title; the stop-word list
   (`the, a, an, programme, show, podcast, radio, bbc, series`) reduced
   "the fit programme" to `{fit}`, which any fit-containing title covers 100%.
   A single surviving token is weak evidence, but it can reach the 0.9
   short-circuit band.
2. **ASCII normalisation strips non-Latin scripts.** The resolver's
   `normalizeForScore` collapses "FIT ज़िंदगी" to "fit", turning it into an
   *exact* match (score 1.0 both directions) — which is how it defeated the
   symmetric `min(forward, reverse)` short-circuit gate that correctly blocks
   e.g. "today" ⊂ "Farming Today". (Rust-side `normalize` in `ranking.rs:85`
   keeps Unicode tokens — the two normalisers already disagree.)
3. **Two independent scorers.** The orchestrator re-scores the same titles with
   its own recall-only `score` (`crates/radiobox-orchestrator/src/ranking.rs:99`,
   asymmetric, drives DeterministicClear/min_plausible thresholds) while the
   resolver uses `scoreTitle` (recall capped 0.99, wrapped symmetric only at
   the short-circuit gate and merge sort). Same stop-word list duplicated in
   three files (`ranking.rs:72`, `candidatePick.ts:3`, `directory.ts:48`).
   The orchestrator can deterministic-clear a subset match the resolver
   deliberately refused to short-circuit.

## Approach

- **Move scoring wholly into the resolver; orchestrator applies thresholds
  only.** `POST /resolve/candidates` returns each candidate with its score;
  delete the orchestrator's `score`/`normalize` and have `select()`
  (`ranking.rs:116`) consume resolver scores. This was flagged as a known risk
  ("Two ranking implementations diverge") in the archived
  `2026-05-05-on-demand-candidate-ranking` design — time to pay it down.
- **Make the one scorer symmetric everywhere**: `min(coverage-of-query,
  coverage-of-title)`, as the short-circuit gate already does — for the merge
  sort and the orchestrator thresholds too.
- **Unicode-aware normalisation**: tokenise on Unicode alphanumerics (match the
  Rust behaviour) so non-Latin title tokens survive and count against reverse
  coverage. "FIT ज़िंदगी" vs "fit" then scores min(1.0, 0.5) = 0.5 — merged set,
  LLM decides, no auto-play.
- **Single-token guard**: a query whose normalised form is one token can never
  enter the ≥0.9 auto-play/short-circuit band unless the match is exact
  *including* title length (i.e. the title also normalises to that one token —
  "pm" → "PM" must keep working). One shared token out of several is capped
  below `high_confidence`.
- Thresholds (`high_confidence` 0.9 / `min_plausible` 0.4 / `margin` 0.3) and
  their env overrides keep their current semantics; only the score feeding them
  changes.
- Contract note: `POST /resolve { kind: "on_demand" }` (deterministic-only
  debug path) should reuse the same resolver scorer — this collapses the
  documented best-effort divergence rather than preserving it.

## Test surface

- Regression: "the fit programme" over a catalog fixture containing FIT ज़िंदगी
  must NOT short-circuit; ends in the merged set below high-confidence.
- Existing invariants stay green: "pm" → PM exact match still short-circuits;
  "today" vs "Farming Today" still blocked (`resolver/tests/unit/mergedSearch.test.ts:117`);
  "Ten Years After Brexit" orchestrator regression (`ranking.rs:305`) re-expressed
  against resolver-provided scores; duplicate-title freshness tie-break; phonetic
  "moral less" → More or Less still lands in the merged (non-auto-play) band.
- Cross-layer: orchestrator `select()` unit tests updated to consume scores from
  the candidate payload; a contract test that the resolver response schema
  carries `score` and the orchestrator never recomputes.
- `make test-local` then `make test-all`.

## Where it lives

- `resolver/src/resolver/candidatePick.ts:5-40` — `normalizeForScore`, `scoreTitle`
- `resolver/src/mergedSearch.ts:111-295` — tier1 pass, short-circuit gate, `mergeAndDedupe` sort
- `resolver/src/catalog/directory.ts:48` — duplicated stop words / phonetic precompute
- `crates/radiobox-orchestrator/src/ranking.rs` — scorer to delete, `select()` to rewire
- `crates/radiobox-orchestrator/src/resolve/candidates.rs:13-53` — candidate DTO gains `score`

## Related

- [[01-ranker-dead-thinking-timeout]] — with the LLM back, the merged band is safe to widen
- [[04-confirm-the-guess]] — the UX net under matches that clear plausible but not certain
- `.scratch/on-demand-catalog-index/01-podcasts-json-catalog.md` (archived change
  `2026-07-07-catalog-from-podcast-directory`) — where the catalog/phonetic behaviour shipped
