# Orchestrator: the scoped-LLM-call block is copy-pasted across 8 skills

Status: ready-for-agent (re-triaged 2026-09-13) — the shared helper now EXISTS: `skills/scoped_extract.rs` (design D7 of `bbc-episode-stepping`), with `bbc.rs` migrated. Remaining is mechanical: migrate the seven other copies (`control_lights/scoped.rs`, `llm_fallthrough.rs`, `maths/skill.rs`, `shopping_list.rs`, `spotify/mod.rs`, `timer.rs`, `weather/mod.rs` — each still calls `VoiceConfig::for_intent()` directly) and collapse the 5 `classify_voice_error` copies. One skill per commit, existing skill tests as the gate, `make test-local` green per diff; preserve the per-skill divergences named below (timer's `state_change.salvaged`, bbc's clarify-on-failure, maths' template fallback, lights' `UnresolvedEntity` mapping) — they are the signal, not the boilerplate.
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
