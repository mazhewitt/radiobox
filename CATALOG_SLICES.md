# Catalog & resolution UX — slice plan

Three near-term slices come out of the "food programme returns the wrong show / play PM is silent" investigation, plus one larger architectural follow-up. They are mostly independent; an order is suggested at the end.

These are working notes, not formal `openspec/changes/` proposals. To promote a slice to a real OpenSpec change, run `/opsx:propose` against that slice's section.

---

## Slice 1 — Spoken error after a failed optimistic confirmation

### Why
When a voice command resolves to `ResolvedPlayable::Programme(_)` (the uncertain on-demand path), the orchestrator speaks "Playing &lt;name&gt;" *before* attempting resolution. If the resolver then returns `unknown_entity` (or any other failure), the user hears the upbeat confirmation and then nothing — no apology, no "I couldn't find that." From the user's POV this looks identical to a hung system. `voice_error_response` suppresses the error speech because a TTS payload already exists from the confirmation step.

Reproducer: say "play PM". "PM" is not in the curated catalog, the Rust voice resolver falls through to `Programme("PM")`, the orchestrator speaks "Playing PM", the resolver fails, and no further speech happens.

### What Changes
- Stop speaking the optimistic "Playing X" confirmation for `ResolvedPlayable::Programme(_)` — only speak it after `resolver /play` returns success. Live stations and curated podcasts (where we have a canonical ID) keep the existing pre-flight confirmation because their failure mode is rarer and the latency saving matters more.
- On voice failure, always speak a user-safe error message even if a confirmation was already spoken. The current `Some(prior_confirmation) → skip error speech` short-circuit is replaced with: speak the error, then attach **both** TTS attempts to the response diagnostics.
- Optionally: introduce a `tts: { confirmation, error }` shape for the diagnostic so callers can see the full audible sequence.

### Capabilities affected
- `spoken-response` (modify): "Voice error command speaks a safe error message" must hold even when a confirmation was already attempted.

### Impact (files / areas)
- `crates/radiobox-orchestrator/src/http.rs` — `execute_voice_play`, `voice_error_response`, possibly `TtsDiagnostic` shape.
- Tests: `/say "play SomethingMissing"` returns 404 *and* speaks an error; existing "playback succeeds, confirmation fails" scenario still passes.

### Done when
- "play PM" (or any unknown name) produces an audible "Sorry, I couldn't find that" — never silence.
- Live-radio and curated-podcast happy paths still have the same single confirmation utterance.

### Dependencies
- None. Self-contained, smallest of the three.

---

## Slice 2 — Confidence-scored on-demand match (no more "first audio link wins")

### Why
`resolver/src/resolver.ts::findFirstAudioResult` treats the first audio result on the BBC search page as the answer. For a short or generic query like "PM", "food programme", or "today", the first result is often related but wrong. The system then plays that show with high confidence and announces it as the requested one.

### What Changes
- Search orchestration is moved from the resolver to the orchestrator - this opens up agentic search capabilites and higher reasoning
- Resolver will read search results from the ARIA/accessibility tree rather than CSS selectors, following the same browser-control pattern already used elsewhere in the resolver.
- Extract multiple audio candidates from the search results instead of trusting the first hit. For each candidate, capture the playable BBC audio link plus the nearby programme/show label from the ARIA snapshot.
- Use deterministic matching first: normalise the spoken query and candidate show title, remove low-value words, and prefer clear exact or near-exact matches when one exists.
- When multiple candidates remain plausible, send a single constrained ranking prompt to the existing Ollama-hosted `gemma4:e4b` model asking it to choose the best matching candidate or `none`.
- when an LLM call is needed an audio note is sent to piper to say "
- If the selected candidate is still low-confidence, return `ResolveNotFoundError` (→ `unknown_entity` 404) instead of confidently playing the wrong thing.
- If Ollama is unreachable from the resolver, fall back to deterministic first-pick behavior so the resolver still functions, but treat LLM ranking as an enhancement rather than a hard dependency.

### Capabilities affected
- `content-resolution` (modify): the on-demand Tier 3 contract's "Content not found does not trigger fallback" scenario gains a sibling — "Low-confidence match is treated as not-found."

### Impact (files / areas)
- `resolver/src/resolver.ts` — replace `findFirstAudioResult` with candidate extraction plus ranking/selection logic; add helpers for ARIA parsing, title normalisation, and confidence assessment.
- `resolver/tests/unit/` — unit tests for title normalisation / deterministic scoring, ARIA fixture parsing, and ambiguous-query selection cases.
- Possibly `resolver/src/resolveRoute.ts` if logging needs to surface the chosen candidate, confidence, or ranking path in the `tried` field on tier exhaustion.

### Done when
- "play PM" no longer blindly plays the first audio result; it either selects the actual `PM` programme from the candidate set or returns `unknown_entity` when no candidate is trustworthy enough.
- "play food programme" reliably returns The Food Programme, never an unrelated show that happened to rank first.
- The resolver can explain its selection path in logs: deterministic exact/near-exact match, LLM-ranked match, or low-confidence not-found.
- A sample of ambiguous queries is covered by fixtures so candidate extraction and ranking behavior stay stable as the BBC search page evolves.

### Dependencies
- Independent of Slice 1, but Slice 1 makes the failure case audible. Worth shipping together so the user actually hears the new "not found" answers.

---

## Slice 3 — Resolver no longer gates podcasts on the curated catalog

### Why
`resolver/src/resolveRoute.ts::resolvePodcast` 404s immediately if `resolvePodcastId(name)` misses the TS catalog. The Rust voice side already does the right thing — when its catalog misses, it falls through to `ResolvedPlayable::Programme(name)` and routes via the on-demand path. But if anything calls `/resolve { kind: "podcast" }` directly with a name *not* in the TS catalog (which today is the same 8 entries as Rust, but doesn't have to be), it gets a 404 even though browser search would have found the show.

This also creates a maintenance trap: two catalogs in two languages with the same data, drifting independently.

### What Changes
- In `resolvePodcast` (TS): on TS catalog miss, fall through to the Tier 3 browser-search path (same flow already used in `resolveOnDemand`) instead of throwing `unknown_entity`.
- The TS `catalog.ts` becomes an *optimisation* (fast Tier 1 RSS via known PID) rather than a *gate*.
- Log when the fallthrough happens so we can see how often the curated catalog actually short-circuits real traffic.
- Drop the `catalog.ts` PID-self-mapping pass-through (`b006qykl: 'b006qykl'`, etc.) once the gate is gone; canonical-ID inputs can be detected by regex if needed.

### Capabilities affected
- `content-resolution` (modify): "Podcast tier order" scenario adds — "Tier 1 RSS is attempted only when the catalog has a known PID; otherwise fall straight through to Tier 3."
- `podcasts` (potentially modify, depending on what the spec says about catalog membership).

### Impact (files / areas)
- `resolver/src/resolveRoute.ts::resolvePodcast` — replace the 404 throw with a fallthrough to the browser-search path.
- `resolver/src/catalog.ts` — possible simplification; no longer used as a hard filter.
- `resolver/tests/unit/routes.test.ts` — new test: unknown-name podcast request triggers Tier 3 path (mocked) rather than 404.

### Done when
- `POST /resolve { kind: "podcast", name: "The Archers" }` (not in TS catalog) goes through Tier 3 instead of 404.
- The two catalogs stop drifting because only one of them (Rust) is authoritative for tool-selection; the TS one is a cache.

### Dependencies
- **Should ship after Slice 2.** Without confidence scoring, a Tier-3 fallthrough for "PM" would confidently play the wrong thing — which is worse than today's 404. Slice 2 makes the fallthrough path safe to expose.

---

## Future thread — Demote / retire the curated catalog entirely

Not a slice yet. Worth revisiting after Slices 1–3 have been live for a bit.

The curated catalog (8 podcasts) is a hand-rolled allowlist. Once the Tier 3 search-and-score path is reliable enough to be the trusted path:

- The catalog stops being needed for *correctness* and only matters for *latency / VPN-avoidance* (Tier 1 RSS works without UK egress; Tier 3 doesn't).
- Decision: keep it as a small fast-path cache (likely yes — Tier 1 RSS is genuinely cheaper) but drop the language-specific Rust copy and source it from one place (probably the resolver, with a `/catalog` endpoint the orchestrator can warm at startup).
- Or: build it dynamically from BBC Sounds' "schedule" / "popular" feeds rather than hand-curating.

Open questions to revisit:
1. How often does the curated catalog actually short-circuit real traffic vs. how often does Tier 3 handle it? (Slice 3 logs answer this.)
2. Is the latency of Tier 3 acceptable for every podcast request, or do we need at least a small hot cache?
3. What's the right way to warm the cache — periodic crawl, on-demand-with-TTL, or static config?

---

## Suggested ordering

```
   Slice 1 ──┐
             ├──► ship together (UX)
   Slice 2 ──┘
        │
        ▼
   Slice 3  (depends on Slice 2's confidence scoring)
        │
        ▼
   Future thread (catalog retirement) — gather data first
```

Slice 1 and Slice 2 are independent and can be done in parallel; ship them together so users hear honest "not found" answers. Slice 3 needs Slice 2's safety net before it can ship. The future thread is intentionally not scoped — it's a re-evaluation, not a known piece of work.
