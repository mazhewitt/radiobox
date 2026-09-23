# Orchestrator: the scoped-LLM-call block is copy-pasted across 8 skills

Status: done (implemented 2026-09-20/21: six skills migrated — shopping_list, weather, timer, maths, control_lights, spotify — plus bbc earlier; llm_fallthrough deliberately NOT migrated, see iteration 6; all five classify_voice_error copies collapsed) — was: the shared helper now EXISTS: `skills/scoped_extract.rs` (design D7 of `bbc-episode-stepping`), with `bbc.rs` migrated. Remaining is mechanical: migrate the seven other copies (`control_lights/scoped.rs`, `llm_fallthrough.rs`, `maths/skill.rs`, `shopping_list.rs`, `spotify/mod.rs`, `timer.rs`, `weather/mod.rs` — each still calls `VoiceConfig::for_intent()` directly) and collapse the 5 `classify_voice_error` copies. One skill per commit, existing skill tests as the gate, `make test-local` green per diff; preserve the per-skill divergences named below (timer's `state_change.salvaged`, bbc's clarify-on-failure, maths' template fallback, lights' `UnresolvedEntity` mapping) — they are the signal, not the boilerplate.
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: high — the single biggest bloat source in the Rust workspace

## Problem

Every scoped skill re-implements the identical 6-step sequence: build
`Input::text` → `VoiceConfig::for_intent()` → open a `voice.intent` `SpanGuard`
with the same three attrs → `ollama::chat(...)` → `span.end(result.is_ok())` →
`tool_call_to_command` → `resolve::resolve` → match-one-expected-variant-else-
`Internal`.

Sites: `skills/bbc.rs:374-412`, `timer.rs:214-246`, `shopping_list.rs:134-157`,
`weather/mod.rs:138-171`, `spotify/mod.rs:166-198`, `maths/skill.rs:152-178`,
`control_lights/scoped.rs:37-68`, `llm_fallthrough.rs:167-190`. The span
construction is byte-identical in all 8, and `classify_voice_error` is
copy-pasted verbatim 5 times (`timer.rs:277`, `shopping_list.rs:185`,
`weather/mod.rs:187`, `spotify/failure.rs:220`, `control_lights/scoped.rs:90`).

The deeper cost is that divergence has already started and is invisible inside
the scaffolding: only timer records `state_change.salvaged`, only bbc has
clarify-on-failure, only maths falls back to a template, only lights maps
`UnresolvedEntity` specially. Real per-skill behaviour is buried in identical
boilerplate, so a reader can't tell signal from copy-paste.

## Deepening opportunity

One deep module — e.g. `scoped_extract(skill_id, prompt, tools) ->
Result<ResolvedCommand, SkillFailure>` in `skills/shared.rs` — with per-skill
variance passed as a small policy value. The interface is the test surface:
today the sequence is only testable 8 times over via each skill; behind one
seam it's testable once, and each skill's test shrinks to its actual policy.

Locality: a change to the span contract, error classification, or the
tool→command mapping lands in one place instead of eight. This also fits the
standing shrink-on-touch rule from `.scratch/archive/oversized-source-files` — bbc.rs
and timer.rs both shed their copy on the next touch.

## Comments

- 2026-09-20 (scratch-loop, iteration 1 of 7): **shopping_list migrated** onto
  `scoped_extract`; shared `classify_voice_error` now lives in
  `skills/scoped_extract.rs` (2 unit tests). Byte-identity proof: `VoiceError::
  OllamaUnreachable` is constructed only in `radiobox-voice/src/ollama.rs`
  (the chat step), and every other `VoiceError` variant already mapped to
  `Internal`, so one `map_err(classify_voice_error)` over all three steps equals
  the old per-step split. New characterisation test (unreachable Ollama →
  `OllamaUnreachable`) written RED against the pre-migration code first.
  `cargo test -p radiobox-orchestrator` EXIT=0 (1651 passed). Diff −46/+116 (the
  + is tests + doc). **Audit of the five classifier copies:** all five map
  identically (lights writes it as `if let`, same result) — safe to collapse one
  per iteration. **Landmine for the lights iteration:** `control_lights/scoped.rs`
  `resolve_error_to_skill_failure` (`UnresolvedEntity` → spoken `UnknownEntity`)
  is a real policy divergence and must NOT be folded into the shared classifier.
  Pre-existing flake noted: `router_tests::index_probe_tests::confident_match_
  confirmation_speaks_the_title_not_the_pid` fails under the `--lib skills::`
  filter on the clean tree too; passes alone and in the full run.
- 2026-09-20 (scratch-loop, iterations 2–3): **weather** (plain block, no
  divergence) and **timer** migrated. Timer's `state_change.salvaged` needed a
  helper extension: `scoped_extract_with_salvage(...) -> (ResolvedCommand, bool)`
  built on a private `scoped_extract_inner(.., decorate: FnOnce(&mut SpanGuard,
  &Result<ToolCall>))`; `scoped_extract` is the no-op-decorator case, byte-
  identical. Set-before-end is structural (`SpanGuard::end` consumes the guard —
  setting after does not compile). Tests: attr present on the emitted span with
  the salvage entry point, absent with the plain one (RED by deleting the
  set_attr), characterisation tests for both skills. Full cargo 1655 passed.
  Reviewer fix: the helper tests no longer `remove_var("OLLAMA_BASE_URL")` —
  siblings in the same binary set that value and run concurrently. Remaining:
  spotify, maths (template fallback), llm_fallthrough, control_lights
  (`resolve_error_to_skill_failure` policy — do not fold).
- 2026-09-20 (scratch-loop, iterations 4–5): **maths migrated** (both warn
  messages preserved by downcasting the four `tool_call_to_command` variants;
  the `resolve` step — new on maths' path — maps `UnresolvedEntity` to `Internal`
  as the old catch-all did, not to a template). **spotify: migration STOPPED by
  the implementer, correctly** — spotify consumes the raw `ToolCall`, never
  `tool_call_to_command`/`resolve`: (a) `heard_text` falls back to `utt.text`
  when the LLM omits it (`tools.rs:55` makes it required → a naive migration
  turns a still-plays turn into a hard `Internal`; real given the gemma-nvfp4
  field-dropping history); (b) a non-`play_spotify` tool name is a `.silent()`
  Internal today, an `UnknownTool` through the helper would SPEAK. Decision:
  add `scoped_extract_tool_call(skill_id, prompt, tools, text) ->
  Result<ToolCall>` (span + config + chat shared; tool-name check, `heard_text`
  fallback and `extract_structured_query` stay visible as policy) — being added
  with the llm_fallthrough iteration, then spotify migrates. Landed meanwhile:
  spotify's private `classify_voice_error` (5th copy) deleted; characterisation
  test pins `OllamaUnreachable` + `.with_tool("play_spotify")`; and a REAL race
  fix — the iteration-1–3 characterisation tests in timer/shopping_list/weather
  called `remove_var("OLLAMA_BASE_URL")` in the shared lib binary, so a
  concurrent sibling could reach the live laptop Ollama mid-test (it fired once
  a fourth consumer existed). Noted, not fixed: `spotify/mod.rs:27` doc says a
  `NoToolCall` is silent, but only the non-`play_spotify` branch is `.silent()`
  (design D7 of `add-spotify-playback`) — doc or code is wrong.
- 2026-09-20 (scratch-loop, iteration 6): **llm_fallthrough — NOT migrated,
  by evidence.** It shares only the ~8-line span+chat core and diverges on six
  axes: `scope=aggregator` with NO `skill` attr (spec: `attrs.skill` is scoped-
  only), `think = ollama::AGGREGATOR_THINK` (a named constant `corpus_replay.rs`
  flips in lockstep), a `deadline_exceeded` attr, `state_change.salvaged`, its
  own classifier returning `UnknownEntity + with_tool`, and — the blocker — the
  span ENDS after chat→command→resolve, so an aggregator turn naming an
  unresolvable station emits `voice.intent ok=false` today; through the helper
  it would emit `ok=true` with a shorter `dur_ms` (mutation-proved via a new
  integration test `voice_intent_spans::aggregator_span_is_not_ok_when_the_tool_
  call_fails_to_resolve`). Today's behaviour is pinned by +3 tests. Verdict:
  strike llm_fallthrough from the remaining list; the issue's "8 copies" premise
  was 7 + 1 look-alike. Spec question surfaced (not acted on): latency-
  observability says `voice.intent dur_ms` is the Ollama round-trip, which the
  aggregator's wider span arguably already violates. Also landed: `scoped_
  extract_tool_call(..) -> Result<ToolCall>` for spotify (span + config + chat
  shared; `#[allow(dead_code)]` until spotify's migration lands).
- 2026-09-21 (scratch-loop, iteration 7 — close): **control_lights** migrated
  (`map_scoped_error`: `UnresolvedEntity` → the spoken `UnknownEntity` refusal
  kept as visible policy; mapping table per construction site in the doc
  comment; 4 tests, 2 RED first) and **spotify** migrated via the new
  `scoped_extract_tool_call` (post-chat policy — silent non-spotify tool,
  `heard_text` fallback, `extract_structured_query` — now
  `spotify_tool_call_to_dispatch_args`, 2 tests RED first). Correction from the
  lights audit: `NoToolCall` is raised in the CHAT step (`ollama.rs:351`), not by
  `tool_call_to_command`; maths' warn attribution fixed accordingly (53a30bf0).
  Final state: helper entry points `scoped_extract`, `scoped_extract_with_salvage`,
  `scoped_extract_tool_call` over one private span+chat body; ZERO private
  `classify_voice_error` copies remain; llm_fallthrough keeps its own block on
  purpose (span ends after resolve). Every iteration ran the full orchestrator
  cargo suite green (1450 lib + integration binaries).
