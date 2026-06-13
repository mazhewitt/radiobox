## Why

A real WhatsApp control request on the Pi — `play Ten Years After Brexit 1. The Economy` (2026-06-13 18:20 CEST) — failed with a ❌ even though the correct episode (`m002xjkx`, a `/sounds/play/` link that would have played the exact episode) **was in the resolver's candidate list**. BBC Sounds search labels every episode result with the *brand* title ("Politically"), so the orchestrator's deterministic token-overlap scorer gave all four candidates ~0 against the heard query, none cleared the `MIN_PLAUSIBLE` pre-gate, and the LLM ranker — which already exists to handle exactly this ambiguity — **was never consulted** (`rank_path: "low_confidence"`). Episode-specific on-demand requests are therefore unresolvable today, and the box silently refuses content it actually found.

This is Phase 2 (content resolution), Tier 1 + Tier 3 on-demand audio, on the Pi deployment.

## What Changes

- **Resolver (Tier 3, VM/`bbc` netns):** enrich BBC Sounds search candidates with the **episode-level title** (e.g. "Ten Years After Brexit — 1. The Economy") instead of collapsing every result to the brand name. `parseSearchCandidates` currently keeps only `title.split(',')[0]` of the link's accessible name, discarding the episode-distinguishing text; the candidate's `title` SHALL carry the episode title (or brand + episode) so episode queries have something to match against.
- **Orchestrator (root netns, Rust):** the deterministic token-overlap score SHALL NOT gate the LLM ranker out. When the resolver returns more than one candidate and no candidate is a deterministic clear match, the orchestrator SHALL hand the merged candidate list to gemma for ranking **regardless of `MIN_PLAUSIBLE`** — so the LLM is the arbiter of ambiguity, with the existing `{ "index": null }` "no confident match" path preserved for genuine non-matches.
- `MIN_PLAUSIBLE` is retained only as a cheap deterministic *fast-path* signal (and for the Ollama-unreachable fallback), **not** as a hard pre-filter that can starve the LLM of a list to look at.
- New observability: distinguish "LLM consulted, returned none" from "list was empty / search found nothing", so a future low-confidence refusal is diagnosable without log forensics.

No breaking changes to the resolver `/resolve/candidates` response *shape* — `title` is an existing field whose *content* becomes episode-aware. No change to VPID extraction or playback: a chosen `/sounds/play/<id>` candidate already resolves and plays the exact episode.

## Capabilities

### New Capabilities

_None._ This refines existing on-demand resolution behaviour.

### Modified Capabilities

- `content-resolution`: the **On-demand candidate extraction and ranking** requirement changes in two ways — (1) Tier-3 candidate `title` carries the episode-level title, not the brand name; (2) the LLM ranking step is reached whenever there is a non-trivial candidate set without a deterministic clear winner, instead of being gated behind a `MIN_PLAUSIBLE` deterministic-score floor. The "deterministic clear match", "LLM returns none", and "Ollama unreachable fallback" scenarios are retained; the "Ambiguous query resolved by LLM" scenario's precondition is broadened.

## Impact

- **Code (resolver, TypeScript):** `resolver/src/resolver/vpidExtraction.ts` (`parseSearchCandidates` / `searchCandidates` — episode-title extraction from the search-results ARIA snapshot). A throwaway aria-snapshot spike is needed first to confirm whether the episode title is in later comma segments of the link name or in a sibling result-card element (drives the exact extraction).
- **Code (orchestrator, Rust):** the on-demand ranking module (`crates/radiobox-orchestrator/src/on_demand.rs` and the `MIN_PLAUSIBLE` gate that produced `rank_path: "low_confidence"`).
- **LLM:** more on-demand turns now reach a single constrained gemma ranking call (`gemma4:e4b-nvfp4`); latency/cost rises only for ambiguous on-demand queries that previously refused outright.
- **Tests:** resolver unit tests for episode-title candidate parsing; orchestrator ranking tests covering the brand-only-title case (the `Ten Years After Brexit` regression) and the empty-list refusal.
- **Out of scope:** Spotify token revocation, the brand-only `play <brand>` path (already works via catalog short-circuit / latest-episode), and wakeword/voice routing.
