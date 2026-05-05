## Why

For short or generic on-demand queries like "PM", "food programme", or "today", the resolver's Tier 3 path treats the first audio link on the BBC search page as the answer (`resolver/src/resolver.ts::findFirstAudioResult`). The orchestrator then plays that show with full confidence and announces it as the requested one, so the user hears confidently-wrong matches instead of a "not found" they can act on. This change introduces multi-candidate extraction plus orchestrator-side ranking so a confidently-wrong match becomes either the right show or an honest `unknown_entity`.

The change also realigns the on-demand search path with [design/DESIGN.md:115-119](../../../design/DESIGN.md) — Tier 3 is documented as ARIA-tree driven, with the tree "compact enough to pass to a local LLM for novel cases", but `findFirstAudioResult` today uses CSS selectors and ignores that hook entirely.

This sits in Phase 3 (on-VM containers). It touches the resolver (Node/VM, `bbc` netns) and the orchestrator (Rust/VM, root netns). No Pi or Tier 1/2 changes.

## What Changes

- **Resolver: replace single-pick search with ARIA-tree candidate extraction.** `findFirstAudioResult` is replaced with a candidate extractor that parses Playwright's `ariaSnapshot()` of the BBC Sounds search results and returns up to N candidates `{ title, href, programme_id }`. CSS selectors are removed from the search path.
- **Resolver: new `POST /search` shape (or extension) for candidate output.** Returns the candidate list plus the search query, so the orchestrator can score without re-driving the browser. The existing `POST /resolve { kind: "on_demand", name }` keeps working but internally uses the candidate path and resolves against the *chosen* candidate.
- **Orchestrator: deterministic title-normalisation matching first.** Lowercase, strip articles/punctuation, score candidates against the heard query. A clear exact or near-exact match (single high-scoring candidate, big margin over the next) is taken without invoking an LLM.
- **Orchestrator: Ollama ranking for ambiguous queries.** When deterministic scoring is inconclusive, the orchestrator sends a single constrained ranking prompt to the existing Ollama `gemma4:e4b` deployment (already used by `radiobox-voice`) asking it to choose the best candidate or `none`. Output schema is fixed; the call is JSON-only.
- **Orchestrator: low-confidence → `unknown_entity`.** If neither deterministic nor LLM ranking yields a confident pick, the orchestrator returns `unknown_entity` (404) rather than playing a guess. This is the visible behaviour change for users.
- **Orchestrator: Ollama-unreachable fallback.** If Ollama is down or returns malformed output, the orchestrator falls back to deterministic first-pick (current behaviour) so on-demand resolution remains functional. LLM ranking is an enhancement, not a hard dependency.
- **Documentation: update `design/DESIGN.md` Tier 3 row** to describe candidate extraction + scoring instead of single-pick metadata extraction; **add a search→rank→play sequence diagram** to `design/sequence-diagrams.md`; note that ranking happens orchestrator-side before `play(content_ref)` and does not cross the `bbc` netns boundary.

Out of scope:

- Slice 1 (audible "not found" speech) is a separate change. This proposal assumes Slice 1 has shipped or ships alongside; without it, the new 404s are silent.
- Slice 3 (resolver podcast Tier 3 fallthrough) is gated on this change but not included here.
- Catalog retirement (the "future thread" in `CATALOG_SLICES.md`) is explicitly out of scope.

## Capabilities

### New Capabilities

None. The behaviour lives inside existing capabilities.

### Modified Capabilities

- `content-resolution`: the on-demand Tier 3 path gains a candidate-ranking step before VPID extraction; the "Fallback behaviour" requirement gains a new scenario for low-confidence matches being treated as not-found.

## Impact

**Code**

- `resolver/src/resolver.ts` — replace `findFirstAudioResult` with an ARIA-snapshot candidate extractor; add helpers for parsing Playwright's YAML ARIA snapshot into `{ title, href, programme_id }` records. `resolveOnDemand` takes a chosen candidate (or query + candidate list) instead of doing the search itself.
- `resolver/src/resolveRoute.ts` — split the on-demand path into "search → return candidates" and "resolve metadata for chosen candidate" so the orchestrator can sit between them. Existing single-call `POST /resolve { kind: "on_demand", name }` is preserved as a thin wrapper that does both internally with deterministic-only scoring (no Ollama from inside the `bbc` netns).
- `crates/radiobox-orchestrator/src/http.rs` — voice on-demand path orchestrates the new search → score → resolve flow. `play_programme` MCP tool gets the same path.
- `crates/radiobox-voice/` — gains a thin "rank candidates" Ollama call (separate from the existing audio-in / tool-call-out usage). Reuses the existing `OLLAMA_BASE_URL` config.
- `resolver/tests/unit/` — fixtures for ARIA snapshots of real BBC search pages (`PM`, `food programme`, `today`, `the archers`); unit tests for candidate extraction and deterministic title scoring.
- `crates/radiobox-orchestrator/tests/` — extend existing `level4_http_e2e` / `mcp_contract` suites with a stubbed Ollama ranker covering: clear-match, ambiguous-resolved-by-LLM, ambiguous-resolved-as-none, Ollama-unreachable-fallback.

**Documentation**

- `design/DESIGN.md` — Tier 3 row + "Why the accessibility tree for Tier 3" prose updated to mention candidate scoring.
- `design/sequence-diagrams.md` — new "Programme — search and rank" diagram.

**Operational**

- No new infra. Ollama is already a runtime dependency for voice. The resolver does not gain an Ollama client; the LLM call lives entirely in root-netns Rust code.
- Latency: deterministic clear-match path is one extra browser navigation round-trip vs today (already paid). Ambiguous path adds one Ollama call (~150-400 ms locally). Worst case is still cheaper than a wrong-show playback.

**Dependencies**

- Soft dependency on Slice 1 (audible spoken errors for `Programme` resolution failures). Without Slice 1 shipped, the new low-confidence 404s are silent and the UX regresses for "play PM"-style cases. The two changes should land together in production.
