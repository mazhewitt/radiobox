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

Implemented in OpenSpec change [`on-demand-candidate-ranking`](openspec/changes/on-demand-candidate-ranking/).

### Why
`resolver/src/resolver.ts::findFirstAudioResult` treated the first audio result on the BBC search page as the answer. For a short or generic query like "PM", "food programme", or "today", the first result was often related but wrong. The system then played that show with high confidence and announced it as the requested one.

### What Changed
- Resolver reads search results from the ARIA/accessibility tree (`ariaSnapshot`) rather than CSS selectors, returning a typed `Candidate[]` list (programme ID, title, href) via `POST /resolve/candidates`.
- Orchestrator (root netns) applies deterministic token-overlap scoring (`ranking::select`) first.
- When the top candidates are too close to call, orchestrator calls Ollama (`gemma4:e4b`) to rank them — the LLM call stays in root netns, never crosses into `bbc` netns.
- Low-confidence results (no candidate above `MIN_PLAUSIBLE`) return `unknown_entity` 404 rather than confidently playing the wrong thing.
- Ollama-unreachable fallback: falls back to highest deterministic candidate above `MIN_PLAUSIBLE` so on-demand still functions without the LLM.
- Gated by `RADIOBOX_ON_DEMAND_RANKING` env var (default off).

### Capabilities affected
- `content-resolution` (modify): the on-demand Tier 3 contract's "Content not found does not trigger fallback" scenario gains a sibling — "Low-confidence match is treated as not-found."

### Done when
- ✅ "play PM" no longer blindly plays the first audio result; it either selects the actual `PM` programme from the candidate set or returns `unknown_entity` when no candidate is trustworthy enough.
- ✅ "play food programme" reliably returns The Food Programme, never an unrelated show that happened to rank first.
- ✅ The orchestrator logs the selection path: `rank_path` ∈ {`deterministic_clear`, `llm_ranked`, `llm_none`, `fallback_deterministic`, `low_confidence`}.
- ✅ Ambiguous-query ARIA fixture set covers `PM`, `food programme`, `today`, `the archers`, `desert island discs`.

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

## Slice 4 — Tier 1 RSS fallback for chosen on-demand candidates

### Why
Surfaced 2026-05-05 testing the Slice 2 ranker against UTM: "play the BBC programme called the kitchen cabinet" reached `play_programme`, the LLM ranker correctly picked `b01klvhq` (`rank_path=llm_ranked chosen_title=The Kitchen Cabinet`), but the resolver then failed at the next step:

```
resolve_failed: MediaSelector returned selectionunavailable for <vpid>
```

For brand-level candidates, `resolver/src/resolveRoute.ts::resolveChosenCandidate` navigates to `/sounds/brand/<id>`, extracts a VPID from the page, and asks MediaSelector for a stream — but BBC requires a Bearer JWT for many on-demand VPIDs and the resolver doesn't carry one. The result is a confident "we found it" followed by an unplayable stream.

The Kitchen Cabinet (`b01klvhq`), like most BBC brands, has a Tier 1 RSS feed (`https://podcasts.files.bbci.co.uk/b01klvhq.rss`) which doesn't need MediaSelector at all. The ranker has done the hard part — naming the right brand — so the resolution layer should use the cheapest tier that can serve it.

### What Changes
- In `resolveChosenCandidate` (TS): once a candidate is chosen, attempt Tier 1 RSS by `programme_id` first (the same `tier1Rss.ts` helper used by `resolvePodcast`). Only fall through to Tier 3 MediaSelector if RSS returns no usable item or the feed doesn't exist.
- The chosen-candidate path becomes Tier 1 → Tier 3, mirroring the catalog-driven path. The difference is that the candidate's `programme_id` was discovered (via search + ranking) rather than known a priori.
- Treat MediaSelector `selectionunavailable` as a hard error after the fallback — no need to keep retrying with login, since RSS would have caught the auth-free case.

### Capabilities affected
- `content-resolution` (modify): the on-demand chosen-candidate flow gains a "Tier 1 RSS attempt for chosen candidate" scenario. The single-call `/resolve { kind: "on_demand", name }` path already has fallback logic; this slice extends the same logic to the orchestrator-driven `/play/chosen` path.

### Impact (files / areas)
- `resolver/src/resolveRoute.ts::resolveChosenCandidate` — try RSS by `candidate.programme_id` before navigating for VPID.
- `resolver/src/tiers/tier1Rss.ts` — minor: confirm it gracefully returns "no items" rather than throwing on a missing feed.
- Tests: new unit case for `/play/chosen` returning a Tier 1 envelope when RSS has the feed; existing Tier 3 path remains for VPIDs without RSS.

### Done when
- `play_programme(programme: "the kitchen cabinet", heard_text: ...)` against a UK-egress resolver returns `tier: "tier1"` with a playable stream URL.
- The orchestrator's resolved tracking shows `source: "tier1"` for that case.
- "play the BBC programme called the kitchen cabinet" produces audible playback end-to-end.

### Dependencies
- Builds on Slice 2 (the ranker's `chosen_programme_id` is the input).
- Independent of Slice 3, but together they collapse the gap between "podcast" and "programme" — both sides of the catalog become RSS-first when RSS exists.

---

## Slice 5 — Voice intent prefers `play_programme` for unknown names

### Why
Surfaced 2026-05-05: saying "hey Jarvis, play the food chain" (or "the kitchen cabinet") routed via `play_podcast` rather than `play_programme`. The Rust fallthrough in `resolve_podcast` then aggressively normalised "food chain" toward catalog entries — `normalise("the food chain") = "foodchain"` doesn't match `"food"` directly, but the Ollama LLM tool-call layer was emitting `play_podcast(name="the food programme")` (auto-correcting "food chain" to a podcast it thought was canonical), which mapped to `b006qnx3` (The Food Programme) and then played "A life through food" — a spectacularly wrong-but-confident match. The Slice 2 ranker never got a chance because the request never reached the on-demand path.

The diagnostic-confirmed workaround was to say "play the BBC programme called the kitchen cabinet", which forces the LLM to emit `play_programme` directly. That's a great accidental probe but a poor user experience.

### What Changes
- Tune the voice `SYSTEM_PROMPT` in `crates/radiobox-voice/src/lib.rs` and/or the tool descriptions in `crates/radiobox-voice/src/tools.rs` so the model is biased to emit `play_programme` for any name the user gives that isn't a station or one of the small set of curated podcast aliases. The cost of false-positives on `play_programme` is small (the ranker will return `unknown_entity` for nonsense); the cost of false-positives on `play_podcast` is the wrong-show problem.
- Optionally tighten `resolve_podcast` normalisation so transcribed near-misses don't silently coerce into canonical IDs.
- Eval: extend `crates/radiobox-voice/tests/eval_corpus.rs` with cases like "play the food chain", "play the kitchen cabinet", "play the food program", "play in our time" and assert tool selection (programme vs podcast) is correct.

### Capabilities affected
- `voice-intent` (modify): "Tool selection prefers programme for unknown names" — make this explicit.

### Impact (files / areas)
- `crates/radiobox-voice/src/lib.rs` — `SYSTEM_PROMPT`.
- `crates/radiobox-voice/src/tools.rs` — `tool_definitions` descriptions.
- `crates/radiobox-voice/src/resolve.rs` — possibly tighten the `play_podcast` → `Programme` fallthrough so it triggers more eagerly.
- `crates/radiobox-voice/tests/eval_corpus.rs` — new ambiguous-name cases.

### Done when
- "play the kitchen cabinet" routes through `play_programme` and reaches the ranker (verified by `[listen] voice intent resolved tool=play_programme` log).
- "play in our time" still routes through `play_podcast` (canonical match, fast Tier 1 RSS).
- The eval corpus covers both directions.

### Dependencies
- Independent of Slice 4. Together they make the voice→ranker→play loop honest end-to-end without requiring users to add ceremonial prefixes.

---

## Slice 6 — Voice audio refusals (gemma4:e4b returning prose instead of tool_call)

### Why
Surfaced 2026-05-05 once `[listen]` error logging was added: `gemma4:e4b` periodically returns the stock string `"I cannot help with that."` in `choices[0].message.content` instead of emitting a tool_call, despite receiving valid audio + tool definitions. The orchestrator maps this to `VoiceError::NoToolCall`, and `suppress_wakeword_no_toolcall_error_tts` swallows it silently for the `wakeword` source — so the user observes "Jarvis isn't listening" with no audible explanation. Verified intermittent across reboots; not introduced by Slice 2.

This is a Gemma audio-mode quirk, not a Radiobox bug, but it materially breaks the voice flow. The choice is between investigating the model (prompt tuning, tool-choice forcing, alternate model) and replumbing the pipeline (separate STT → text-mode tool call) so the audio path stops being a single opaque LLM call.

### What Changes
Investigation slice — outcomes drive the actual change. Likely sub-options:
- **Prompt tuning**: rephrase `SYSTEM_PROMPT` and/or the tool descriptions to reduce the model's tendency to refuse (e.g. add explicit "you must call a tool; never reply with prose" framing, leaving the existing `tool_choice: auto`).
- **Force tool selection**: set `tool_choice: "required"` (OpenAI-compat) or equivalent so the model can't return content-only responses.
- **Audible failure**: stop suppressing `NoToolCall` for `wakeword` source, or speak a different short prompt ("I didn't catch that, try again") so the user knows to retry.
- **Architectural**: replace the audio-LLM call with separate STT (e.g. whisper.cpp container in the satellite or VM) → text into the existing tool-selection prompt. Removes Gemma audio-mode entirely; cost is another moving piece.

### Capabilities affected
- `voice-intent` (modify): the "model fails to pick a tool" case becomes explicit and audible.

### Impact (files / areas)
- `crates/radiobox-voice/src/lib.rs` and `ollama.rs` — prompt + tool_choice changes.
- `crates/radiobox-orchestrator/src/http.rs::suppress_wakeword_no_toolcall_error_tts` — relax suppression once the underlying issue is reduced.
- Possibly: new STT container under `deploy/ansible/roles/`.

### Done when
- "play the kitchen cabinet" via wakeword reliably reaches `[listen] voice intent resolved` rather than `voice intent failed` — measured against a small repeatable utterance set.
- When the model genuinely can't pick a tool, the user hears a recognisable prompt to retry rather than silence.

### Dependencies
- Independent of Slices 4 and 5. Worth doing after them because the success criterion ("voice flow plays the right thing") only becomes verifiable once the rest of the pipeline is honest.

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
             ├──► shipped together (UX)
   Slice 2 ──┘   (Slice 2 = on-demand-candidate-ranking, completed)
        │
        ▼
   Slice 4  ◄── unblocks brand candidates with RSS feeds (today's gap)
        │
        ▼
   Slice 5  ◄── voice intent picks play_programme more often
        │
        ▼
   Slice 3  ◄── safe to ship once Slices 2 + 4 + 5 are reliable
        │
        ▼
   Slice 6  ◄── audio-refusal investigation (deeper)
        │
        ▼
   Future thread (catalog retirement) — gather data first
```

Slice 1 and Slice 2 shipped together so users hear honest "not found" answers. Slices 4 and 5 close the gap discovered in Slice 2 testing — without them the ranker is correct but the end-to-end "hey Jarvis play X" loop still fails on common queries. Slice 3 needs Slices 2/4/5's safety net before it can ship. Slice 6 is investigation-shaped — its scope is determined by what the audio refusal experiments find. The future thread is intentionally not scoped.
