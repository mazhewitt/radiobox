## Context

The on-demand resolution path lives in two places today:

- [resolver/src/resolver.ts:21-55](../../../resolver/src/resolver.ts) — `findFirstAudioResult` runs `document.querySelector('a[href*="/sounds/play/"]')` against the rendered BBC Sounds search page and returns the first hit. There is no candidate set, no scoring, no notion of confidence.
- [resolver/src/resolveRoute.ts:123-152](../../../resolver/src/resolveRoute.ts) — `resolveOnDemand` calls `findFirstAudioResult`, navigates to the chosen page, extracts the VPID, and feeds it into the Tier 2 MediaSelector client.

The orchestrator's voice path (`crates/radiobox-orchestrator/src/http.rs`) treats the resolver's response as authoritative — when `Programme(name)` resolves successfully, the user hears "Playing &lt;whatever-the-resolver-said&gt;" with no opportunity to disagree.

Two existing capabilities make this slice cheaper than it looks:

1. **The resolver already exposes a candidate-friendly primitive.** `POST /search` ([resolver/src/index.ts:118-147](../../../resolver/src/index.ts)) navigates to the search URL and returns Playwright's `ariaSnapshot()` YAML of the results region — exactly the shape the LLM-ranking design hook in [design/DESIGN.md:119](../../../design/DESIGN.md) anticipates.
2. **The orchestrator already has an Ollama client.** [crates/radiobox-voice/src/ollama.rs](../../../crates/radiobox-voice/src/ollama.rs) wraps `gemma4:e4b` over Ollama's OpenAI-compat endpoint, configured via `OLLAMA_BASE_URL`. The voice path uses it for audio→tool-call; we will reuse the same client for text→ranking.

Constraints:

- The resolver runs inside Gluetun's `bbc` netns and has no LAN reachability to Ollama. Any LLM call must originate from the orchestrator (root netns).
- The `bbc` ↔ root contract is logical: orchestrator → resolver flows are `play(content_ref)` style. Adding a "rank these candidates" callback from inside the resolver would break that.
- Browser automation must use the accessibility tree, not CSS selectors ([CLAUDE.md](../../../CLAUDE.md), [design/DESIGN.md:115](../../../design/DESIGN.md)).
- The single-call `POST /resolve { kind: "on_demand", name }` is used by direct callers (operators, the legacy debug path) and must keep working without orchestrator-side ranking — those callers get deterministic-only behaviour.

## Goals / Non-Goals

**Goals:**

- "play PM" returns the actual `PM` programme or `unknown_entity` — never a confidently-wrong show.
- The resolver's on-demand search path uses ARIA, not CSS, bringing it into line with the documented Tier 3 strategy.
- Ranking decisions are explainable: logs show whether a candidate was selected by deterministic match, LLM rank, or rejected as low-confidence.
- LLM ranking is an enhancement — Ollama unavailability degrades to today's behaviour, not to outage.
- Documentation matches reality: the Tier 3 row in DESIGN.md and the sequence diagrams reflect candidate-and-rank, not first-pick.

**Non-Goals:**

- Audible spoken errors for "not found" (Slice 1, separate change).
- Removing `catalog.ts` gating on the podcast Tier 3 fallthrough (Slice 3, depends on this).
- Retiring the curated catalog entirely (future thread).
- Improving Tier 1/Tier 2 paths or live-radio resolution.
- Caching candidate sets across queries (out of scope; can be revisited later).
- Self-hosted ranker / fine-tuned model — we use the existing `gemma4:e4b`.

## Decisions

### Decision 1: Ranking lives in the orchestrator, not the resolver

**Choice:** The resolver returns candidates; the orchestrator applies deterministic scoring and (when ambiguous) calls Ollama. The single-call `POST /resolve { kind: "on_demand" }` keeps a deterministic-only fast path for non-orchestrator callers.

**Rationale:**

- The `bbc` netns has no Ollama reachability. Adding a cross-netns LLM call from the resolver would mean either piercing the netns boundary (rejected by [design/DESIGN.md:50-51](../../../design/DESIGN.md)) or running an Ollama-side proxy in root netns — strictly worse than letting the orchestrator do it directly.
- `radiobox-common` already owns name → canonical ID resolution per [design/DESIGN.md:65](../../../design/DESIGN.md). Putting candidate-ranking in the same component (orchestrator-side) keeps "name resolution" in one place rather than splitting it across services.
- The MCP tool surface already includes `search_bbc_sounds` ([design/DESIGN.md:138](../../../design/DESIGN.md)) — that's the natural future caller of the new resolver `/search` shape, and it lives in the orchestrator.

**Alternatives considered:**

- *Resolver does ranking, calls Ollama via Gluetun port-publish back into root netns.* Rejected: complicates the netns contract for a use case that doesn't need it; the resolver would gain a runtime dependency on a service in a different namespace; harder to test (resolver tests would need an Ollama stub).
- *Orchestrator drives the browser directly.* Rejected: the browser is intentionally `bbc`-namespaced (UK IP, BBC ID session). Pulling browser control into the orchestrator violates the "URLs never leave bbc" invariant.

### Decision 2: ARIA snapshot YAML is parsed, not consumed by the LLM directly

**Choice:** The resolver parses `ariaSnapshot()` YAML into a structured `Candidate[]` list and returns JSON. The LLM ranks over `{ index, title }` pairs, not raw YAML.

**Rationale:**

- Token budget. A full BBC Sounds search results snapshot is several hundred lines of YAML; ranking 5-8 `{ title }` strings keeps the prompt under ~200 tokens and the response under ~20.
- Determinism. Title-based scoring is testable from fixtures; YAML-shape changes don't break the ranker prompt.
- Cleanliness of contract. Resolver returns a typed list; orchestrator's job is text-on-text reasoning.

**Alternatives considered:**

- *Pass the full ARIA YAML to the LLM and ask it to extract + rank in one go.* Rejected: large variance in token usage, harder to evaluate, brittle to BBC layout changes, no path to a deterministic-only fast path.
- *Use Playwright's structured `getByRole` queries to skip the snapshot entirely.* Considered for a follow-up; for the first cut, snapshotting once and parsing is simpler than driving multiple role-based locators per search.

### Decision 3: Two-stage scoring — deterministic first, LLM only for ambiguity

**Choice:**

1. Normalise query and candidate titles (lowercase, strip punctuation, drop low-value words `the/a/an/programme/show/podcast`).
2. Score each candidate with a token-overlap / edit-distance hybrid.
3. If one candidate scores above `HIGH_CONFIDENCE` (e.g. 0.9) AND beats the next by `MARGIN` (e.g. 0.3), pick it.
4. If no candidate scores above `MIN_PLAUSIBLE` (e.g. 0.4), return `unknown_entity`.
5. Otherwise (multiple plausible), call Ollama.

**Rationale:**

- Most queries are unambiguous (`"in our time"`, `"desert island discs"`) and shouldn't pay an Ollama call. Deterministic-only handles them in <50 ms.
- Edge cases (`"PM"`, `"today"`, `"food programme"`) are exactly where token-overlap is weak and an LLM is most useful.
- Bounded LLM exposure: at most one call per query, with a short fixed prompt.

Thresholds are configurable via env vars (`RADIOBOX_RANK_HIGH_CONFIDENCE`, `RADIOBOX_RANK_MIN_PLAUSIBLE`, `RADIOBOX_RANK_MARGIN`) so tuning doesn't require a redeploy.

**Alternatives considered:**

- *Always call the LLM.* Rejected: latency tax on the common case, harder to test deterministically.
- *Never call the LLM.* Rejected: doesn't solve "PM" — that's the failing case.

### Decision 4: Ollama prompt is JSON-output-only with a fixed schema

**Choice:** A single user message with a small system prompt asking the model to return `{ "index": <int> | null, "reason": <short string> }`. We validate the response and treat any parse failure or out-of-range index as "no confident match".

**Rationale:**

- `gemma4:e4b` already follows the pattern via Ollama's structured-output path used by the voice tool-call flow; reusing the same JSON-only convention keeps the new code small.
- Treating malformed output as "not found" is safer than guessing — same failure-mode philosophy as Slice 1's "speak the error".

### Decision 5: Ollama unreachable falls back to deterministic first-pick

**Choice:** If the Ollama call errors (timeout, connection refused, malformed JSON), the orchestrator picks the highest-scoring deterministic candidate and proceeds. Logged as `rank_path: "fallback_deterministic"`.

**Rationale:**

- LLM ranking is an enhancement. Removing it shouldn't take the resolver down for ambiguous queries.
- Today's behaviour is "first audio link wins", which is *worse* than "highest deterministic score wins". So the fallback is strictly better than current state.
- Operational simplicity: no separate health check; the call site itself surfaces the failure.

### Decision 6: Logging surfaces the selection path

Every on-demand resolve logs one of:

- `rank_path: "deterministic_clear"` — single high-scoring candidate
- `rank_path: "deterministic_clear_tie_broken"` — top-2 close, LLM resolved
- `rank_path: "llm_ranked"` — LLM picked from plausible set
- `rank_path: "llm_none"` — LLM returned `none`, treated as `unknown_entity`
- `rank_path: "fallback_deterministic"` — Ollama failed, picked top deterministic
- `rank_path: "low_confidence"` — no candidate over `MIN_PLAUSIBLE`, returned `unknown_entity`

The chosen `programme_id`, `title`, deterministic score, and (where applicable) the LLM's `reason` field are also logged. Operators reading `journalctl -u radiobox-orchestrator` should be able to answer "why did 'PM' resolve to X?" without rerunning.

## Risks / Trade-offs

- **[ARIA YAML schema drift]** BBC's search page layout changes break candidate extraction. → Mitigation: capture 4-5 real ARIA snapshots as fixtures in `resolver/tests/unit/fixtures/`; unit tests run candidate extraction against fixtures; a CI failure surfaces the drift before users see it.
- **[Latency increase on the ambiguous path]** Adding an Ollama call costs 150-500 ms. → Mitigation: only fire on ambiguous queries (most queries are unambiguous); set a 1.5 s timeout on the call; fall back to deterministic on timeout. Slice 1 already gets the user audible feedback so the perceived latency is bounded.
- **[Threshold tuning is empirical]** `HIGH_CONFIDENCE` and `MARGIN` will need real-traffic tuning. → Mitigation: env-var configurable; logs include the score so we can replay decisions; `sounds/manifest.toml` corpus can be extended with ambiguous-query fixtures for offline tuning.
- **[Resolver internal API drift]** Splitting the on-demand path inside the resolver means existing callers of `POST /resolve { kind: "on_demand" }` (debug, operator scripts) need to keep working. → Mitigation: keep `POST /resolve` as a wrapper that internally runs deterministic-only ranking and returns a single result. Only the orchestrator uses the new candidate-returning path.
- **[Two ranking implementations diverge]** If the resolver's deterministic-only path uses a different scoring routine than the orchestrator's deterministic-first stage, behaviour differs by caller. → Mitigation: scoring lives in one place (the orchestrator), and the resolver's `POST /resolve` wrapper calls the orchestrator… *no* — that's a circular dep. Actual mitigation: scoring is duplicated (resolver does a thin "best-by-token-overlap" version, orchestrator does the full thing) and the resolver's debug path is documented as best-effort. Not a user-facing concern.
- **[Ollama prompt-injection via candidate titles]** A BBC programme title containing prompt-injection phrasing could confuse the ranker. → Mitigation: titles are passed as data fields in a JSON-output prompt, not interpolated into instructions. Worst case: model returns `none` and we 404. Same blast radius as today's wrong-pick.

## Migration Plan

This is a behavioural change behind existing endpoints; no schema migration. Rollout:

1. Land the resolver-side candidate extractor + fixtures behind an internal flag (off by default). `POST /resolve { kind: "on_demand" }` keeps current behaviour.
2. Land the orchestrator-side scoring + Ollama ranker, gated by `RADIOBOX_ON_DEMAND_RANKING=on`. Default off in production until validated.
3. Run the existing `eval_corpus` test in `crates/radiobox-voice/tests/eval_corpus.rs` extended with an ambiguous-query set (`PM`, `today`, `food programme`, etc.) to validate decisions.
4. Flip the flag on in the dev VM, exercise on real BBC traffic for a session, then enable in production deploy.
5. Remove the flag once stable.

Rollback: flip `RADIOBOX_ON_DEMAND_RANKING=off` and the orchestrator skips ranking, falling back to the resolver's deterministic-only `POST /resolve` path.

## Open Questions

- **Q1:** What's the right value of `MIN_PLAUSIBLE`? Initial guess 0.4, but real-traffic data from Slice 3's logging (once that ships) will inform this. Defer tuning until after Slice 3.
- **Q2:** Should the LLM ranker see the user's *raw* heard query or a normalised version? Leaning raw — the model can handle "play PM please" or "PM" or "the PM news show" better than a normaliser can. Confirm during implementation.
- **Q3:** Do we want to expose the rank decision (`rank_path`, `score`, `reason`) on the MCP envelope as a debug field, or keep it logs-only? Leaning logs-only for the first cut to avoid contract churn; can add later.
