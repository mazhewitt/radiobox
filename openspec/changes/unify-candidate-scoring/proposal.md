# Proposal: unify-candidate-scoring

## Why

On 2026-07-12 "play the fit programme" (an ASR mishear of "the food
programme") auto-played **FIT ज़िंदगी**, a Hindi-language fitness show, via
`catalog_short_circuit` with score 1.0 — no Tier 3, no LLM, no confirmation.
Two scoring defects compounded: stop-word stripping collapsed the query to the
single token `fit` (one surviving token is weak evidence but can reach the
0.9 auto-play band), and the resolver's ASCII-only normalisation deleted the
non-Latin half of the title, turning a half-match into an "exact" 1.0 that
defeated the symmetric short-circuit gate.

Structurally, the same titles are scored twice by two divergent
implementations: the resolver's `scoreTitle`
(`resolver/src/resolver/candidatePick.ts`, recall capped at 0.99, symmetric
only at the short-circuit gate) and the orchestrator's `score`
(`crates/radiobox-orchestrator/src/ranking.rs`, asymmetric, drives
`deterministic_clear`/`min_plausible`), with the stop-word list duplicated in
three files. The two normalisers already disagree on Unicode. "Two ranking
implementations diverge" was flagged as a known risk in the archived
`2026-05-05-on-demand-candidate-ranking` design; this pays it down.

Promotes `.scratch/on-demand-search-accuracy/03-unify-scoring-close-loopholes.md`
(ready-for-agent, slice 3 of the 2026-07-12 asked-vs-served audit).

## What Changes

- **One scorer, resolver-owned.** `POST /resolve/candidates` returns each
  candidate with its `score`; the orchestrator deletes its `score`/`normalize`
  and `select()` applies thresholds to resolver-provided scores only. The
  `POST /resolve { kind: "on_demand" }` debug path reuses the same scorer,
  collapsing the documented best-effort divergence.
- **Symmetric everywhere:** `min(coverage-of-query, coverage-of-title)` — the
  rule the short-circuit gate already applies — now also drives the merge sort
  and the orchestrator's threshold decisions.
- **Unicode-aware normalisation:** tokenise on Unicode alphanumerics (matching
  the current Rust behaviour) so non-Latin title tokens survive and count
  against reverse coverage. "FIT ज़िंदगी" vs "fit" scores min(1.0, 0.5) = 0.5 —
  merged set, LLM decides, no auto-play.
- **Single-token guard:** a query whose normalised form is one token can never
  enter the ≥`HIGH_CONFIDENCE` auto-play/short-circuit band unless the title
  also normalises to exactly that one token ("pm" → "PM" keeps working).
- **One stop-word list**, defined once in the resolver instead of three files.
- Thresholds (`HIGH_CONFIDENCE` 0.9 / `MIN_PLAUSIBLE` 0.4 / `MARGIN` 0.3) and
  their env overrides keep their current semantics; only the score feeding
  them changes.

## Capabilities

### Modified Capabilities

- `content-resolution`: gains a "single canonical candidate scorer"
  requirement (resolver-owned, symmetric, Unicode-aware, single-token
  guarded); the "On-demand candidate extraction and ranking" and "Tier
  ordering by content type" requirements are modified so the candidate list
  carries `score`, the orchestrator never recomputes it, and the
  short-circuit gate references the canonical scorer.

## Impact

- **Resolver:** `resolver/src/resolver/candidatePick.ts` (scorer +
  normaliser), `resolver/src/mergedSearch.ts` (tier1 pass, short-circuit
  gate, merge sort), `resolver/src/catalog/directory.ts` (deduplicated stop
  words / phonetic precompute), candidate response schema gains `score`.
- **Orchestrator:** `crates/radiobox-orchestrator/src/ranking.rs` (delete
  `score`/`normalize`, rewire `select()` to consume payload scores),
  `crates/radiobox-orchestrator/src/resolve/candidates.rs` (DTO gains
  `score`). The LLM ranker call shape and `rank_path` taxonomy are unchanged.
- **Cross-service contract:** the resolver→orchestrator candidate payload is
  the deploy-ordering surface — the orchestrator must tolerate a missing
  `score` (or the resolver deploy first) during rollout; both ship from the
  same repo to the same Pi so a single coordinated deploy is acceptable.
- **Tests:** regression "the fit programme" vs a FIT ज़िंदगी catalog fixture
  must not short-circuit; existing invariants stay green ("pm" → PM,
  "today" vs Farming Today, "Ten Years After Brexit" re-expressed against
  resolver scores, duplicate-title freshness tie-break, phonetic
  "moral less" → More or Less in the non-auto-play band). `make test-local`
  then `make test-all`.
