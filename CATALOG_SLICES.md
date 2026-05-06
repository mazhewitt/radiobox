# Catalog & resolution UX — slice plan

Near-term slices coming out of the "food programme returns the wrong show / play PM is silent" investigation, plus one larger architectural follow-up.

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

## Slice 3 — Unify `play_podcast` and `play_programme` into one tool

Shipped via OpenSpec change [`unify-play-tools`](openspec/changes/unify-play-tools/).

### Why
Today the voice LLM is asked to choose between two tools that are really the same intent at different latencies:
- `play_podcast(name)` — fast (Tier 1 RSS) but only works for the curated catalog
- `play_programme(name)` — slower (Tier 3 browser search) but works for anything

The LLM has to predict which catalog the user's request lives in. It gets this wrong in both directions:

- **Short or generic queries skew toward `play_podcast` and over-match the catalog.** Surfaced 2026-05-05: "hey Jarvis, play the food chain" routed via `play_podcast`; the Ollama tool-call layer auto-corrected to `play_podcast(name="the food programme")` → `b006qnx3`, and the system played "A life through food" — a confident wrong answer the Slice 2 ranker never got a chance to catch.
- **Even when the user works around tool selection** by saying "play the BBC programme called the kitchen cabinet" (forcing `play_programme`), the resolver used to navigate to `/sounds/brand/<id>` and hit MediaSelector `selectionunavailable` (legacy `apple-ipad-hls` auth required) — when the same brand has a Tier 1 RSS feed (`https://podcasts.files.bbci.co.uk/b01klvhq.rss`) that plays without auth. **Now resolved**: the `audio-mediaselector-pc-cvid-shape` change switches to the anonymous `pc/cvid` shape and adds RSS-promote-at-merge, so Kitchen Cabinet is found via RSS and plays directly.
- **The TS catalog acts as a hard gate** — `resolveRoute.ts::resolvePodcast` 404s on TS-catalog miss even when browser search would have found the show. Two catalogs in two languages drift independently.

All three symptoms have the same root cause: an artificial `podcast` vs `programme` split in the tool surface and the resolver.

### Idea
Give the LLM **one** play-an-audio tool (e.g. `play_audio(name)`). Behind it:

1. **Try Tier 1 first** against the curated catalog. If a deterministic-clear match exists (single candidate well above the ranker's clear-win threshold), play it and skip Tier 3 entirely — preserves today's Chromium-free fast path for curated podcasts and keeps UK-egress requirements unchanged for those queries.
2. **Otherwise** run Tier 1 + Tier 3 in parallel, merge candidates by `programme_id`, and hand the merged list to the on-demand ranker (Slice 2). When the same programme appears via both tiers, prefer the Tier 1 entry — RSS plays without auth and without MediaSelector's `selectionunavailable` quirks.

The chosen candidate carries its tier annotation through to playback, so the resolver doesn't need a separate post-hoc Tier 1 fallback for chosen candidates — if RSS exists for the brand, Tier 1 was in the merged list and won the duplicate-resolution.

### What Changes
- **Voice layer**: replace `play_podcast` and `play_programme` with a single `play_audio(name)` tool. Update `SYSTEM_PROMPT` and tool descriptions in `crates/radiobox-voice/`.
- **Resolver**: new merged-search endpoint that runs Tier 1 (catalog RSS) and Tier 3 (ARIA browser search) in parallel, dedupes by `programme_id`, returns a unified `Candidate[]`. Tier annotation is carried on each candidate but hidden from the ranker prompt (titles are titles).
- **Resolver**: short-circuit Tier 3 when Tier 1 returns a deterministic-clear hit.
- **Resolver**: chosen candidate carries its tier; playback uses the carried tier directly. No more `selectionunavailable` after a confident pick.
- **Catalog**: `resolver/src/catalog.ts` becomes pure optimisation (fast Tier 1 RSS via known PID), not a gate. Drop the PID-self-mapping pass-through (`b006qykl: 'b006qykl'`) — canonical-ID inputs detected by regex if needed.
- **Tier 1 helper**: confirm `tier1Rss.ts` returns "no items" gracefully on missing feed rather than throwing — needed because the merged path may probe RSS for brand IDs that don't have one.
- **Logging**: log when curated catalog short-circuits vs. when the merged path runs, so we can see how often the catalog actually saves a Tier 3 round-trip (useful input for the catalog-retirement future thread).
- **Eval corpus**: extend `crates/radiobox-voice/tests/eval_corpus.rs` with cases like "play the food chain", "play the kitchen cabinet", "play the food program", "play in our time" — assert each reaches the ranker with the right candidate.

### Capabilities affected
- `voice-intent` (modify): replace dual-tool selection with a single `play_audio` tool.
- `content-resolution` (modify): on-demand contract gains a "merged Tier 1 + Tier 3 candidate list" scenario; Tier 1 RSS becomes the catalog optimisation rather than the gate.
- `podcasts` (potentially modify, depending on what the spec says about catalog membership).

### Impact (files / areas)
- `crates/radiobox-voice/src/lib.rs` — `SYSTEM_PROMPT`, single-tool flow.
- `crates/radiobox-voice/src/tools.rs` — replace tool definitions.
- `crates/radiobox-voice/src/resolve.rs` — collapse `Podcast` / `Programme` branches to one `Audio` path.
- `resolver/src/resolveRoute.ts` — new merged-search path; `resolveChosenCandidate` honours carried tier.
- `resolver/src/catalog.ts` — drop PID self-mapping; demote to optimisation.
- `resolver/src/tiers/tier1Rss.ts` — confirm graceful "no items" on missing feed.
- `crates/radiobox-orchestrator/src/http.rs` — voice → resolver wiring for the unified tool.
- Tests: orchestrator + resolver unit tests for the merged path; voice eval corpus additions.

### Done when
- "play the kitchen cabinet" via voice plays the show end-to-end with `tier: "tier1"` on the resolved envelope.
- "play the food chain" no longer coerces to "the food programme" — either reaches the right candidate or returns `unknown_entity`.
- "play in our time" still hits the Tier 1 fast path with no Chromium round-trip (verified by the short-circuit log).
- `POST /resolve { kind: "audio", name }` (or whatever the unified shape is) handles names not in the TS catalog without 404, going through Tier 3 instead.
- The eval corpus covers ambiguous-name cases without ceremonial prefixes ("the BBC programme called …").

### Follow-on: non-RSS brand playback via `pc/cvid` (shipped 2026-05-06)

The Tier 3 → MediaSelector path in Slice 3 used `mediaset/apple-ipad-hls/vpid` which returned `selectionunavailable` for nearly all non-catalog brand episodes (PM, Today, More or Less, The Kitchen Cabinet, etc.). Root cause: the legacy shape required BBC session authentication.

**Resolved by OpenSpec change [`audio-mediaselector-pc-cvid-shape`](openspec/changes/archive/2026-05-06-audio-mediaselector-pc-cvid-shape/)** with three key changes:

1. **MediaSelector shape**: Switched from `mediaset/apple-ipad-hls/vpid` (auth-gated, returns selectionunavailable) to `mediaset/pc/cvid/urn:bbc:pips:pid:` (anonymous, signed-URL geo-gated by UK IP only). This is the shape BBC's own web player uses; no Bearer JWT or cookies needed.

2. **RSS-promote-at-merge**: After Tier 3 search returns candidates, resolver issues parallel `HEAD` requests (5s timeout) to `podcasts.files.bbci.co.uk/<programme_id>.rss` for each `/sounds/brand/<id>` candidate. Any 200 response is promoted to Tier 1, so brands like The Kitchen Cabinet that have public RSS feeds are served via Tier 1 instead of browser automation. Non-200 (404, timeout, network error) remain Tier 3.

3. **Observability**: Added structured logging for MediaSelector failures (mediaset, vpid, result code, URL, duration) so operators can see why a candidate failed instead of guessing from silence.

**Effect**: "play today" (Tier 3, no RSS), "play PM" (Tier 3, no RSS), "play more or less" (Tier 3, no RSS), and "play the kitchen cabinet" (Tier 3 search → RSS-promoted to Tier 1) all now play end-to-end instead of hanging on `selectionunavailable`. Tested live on UTM: all four resolve and play within 60s.

### Resolved decisions
- **Short-circuit on high-confidence Tier 1 hit.** When the curated catalog returns a deterministic-clear match, skip Tier 3 entirely. Preserves today's Chromium-free fast path for curated podcasts and keeps UK-egress requirements unchanged for those queries.

### Open questions
- Does the merged-then-rank flow change the ranker's prompt? Probably not — titles are still titles — but the tier annotation should be hidden from the LLM so it doesn't bias the choice.

### Dependencies
- Builds on Slice 2 (the ranker consumes the merged list).
- Independent of Slice 4.

---

## Slice 4 — Voice audio refusals (gemma4:e4b returning prose instead of tool_call)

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
- Independent of Slice 3. Worth doing after it because the success criterion ("voice flow plays the right thing") only becomes verifiable once the rest of the pipeline is honest.

---

## Future thread — Demote / retire the curated catalog entirely

Not a slice yet. Worth revisiting after Slice 3 has been live for a bit.

The curated catalog (8 podcasts) is a hand-rolled allowlist. Once the Tier 3 search-and-score path is reliable enough to be the trusted path:

- The catalog stops being needed for *correctness* and only matters for *latency / VPN-avoidance* (Tier 1 RSS works without UK egress; Tier 3 doesn't).
- Decision: keep it as a small fast-path cache (likely yes — Tier 1 RSS is genuinely cheaper) but drop the language-specific Rust copy and source it from one place (probably the resolver, with a `/catalog` endpoint the orchestrator can warm at startup).
- Or: build it dynamically from BBC Sounds' "schedule" / "popular" feeds rather than hand-curating.

Open questions to revisit:
1. How often does the curated catalog actually short-circuit real traffic vs. how often does the merged path handle it? (Slice 3's short-circuit logging answers this.)
2. Is the latency of Tier 3 acceptable for every podcast request, or do we need at least a small hot cache?
3. What's the right way to warm the cache — periodic crawl, on-demand-with-TTL, or static config?

---

## Suggested ordering

```
   Slice 1 ──┐
             ├──► shipped together (UX + ranker)
   Slice 2 ──┘   (Slice 2 = on-demand-candidate-ranking, completed)
        │
        ▼
   Slice 3  ◄── unify play_podcast/play_programme; collapses tool selection,
        │         chosen-candidate playback, and catalog gating into one
        │         architectural change
        ▼
   Slice 4  ◄── audio-refusal investigation; success measurable once the
        │         rest of the pipeline is honest
        ▼
   Future thread (catalog retirement) — gather data first
```

Slices 1 + 2 shipped together so users hear honest "not found" answers. Slice 3 is the architectural move that makes the voice→ranker→play loop reliable end-to-end without ceremonial prefixes — one unified `play_audio` tool with a resolver that merges Tier 1 + Tier 3 candidates and short-circuits on high-confidence catalog hits. Slice 4 is investigation-shaped — its scope is determined by what the audio refusal experiments find. The future thread (catalog retirement) is intentionally not scoped; gather telemetry from Slice 3's short-circuit logging first.
