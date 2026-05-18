# latency-observability spec references `RADIOBOX_ASR_ENABLED` (removed)

Status: resolved
Resolved: 2026-05-18 — folded into `openspec/changes/tighten-voice-turn-latency-budget/` (slice 3). The change's delta spec at `specs/latency-observability/spec.md` rewrites the `voice.asr` and `voice.intent` emission rules without the `RADIOBOX_ASR_ENABLED` clause and adds new `attrs.scope`/`attrs.skill` requirements. Spec sync into the canonical `openspec/specs/latency-observability/spec.md` happens at `openspec archive` time.
Reported: 2026-05-18
Reporter: mazda (caught by section 9.1 straggler grep on `remove-voice-intent-audio-path`)

## What

`openspec/changes/remove-voice-intent-audio-path/` removed `RADIOBOX_ASR_ENABLED`
from the orchestrator config and made ASR mandatory. The change carried a
delta for `speech-understanding`, which on archive will rewrite the
canonical `openspec/specs/speech-understanding/spec.md` correctly.

The **canonical `openspec/specs/latency-observability/spec.md` was NOT
touched** (out of scope for that change's spec set). It still says:

- Line 96: `voice.asr` is "Emitted on every `/listen` when `RADIOBOX_ASR_ENABLED=true`" → should be: emitted on every `/listen` (unconditional now).
- Line 98: `voice.intent` is "Emitted ONLY on the gemma path: i.e. when `RADIOBOX_ASR_ENABLED=false`, OR when `voice.regex_match.matched=false`, OR when `voice.asr.ok=false` and the configured fallback routes to gemma." → the first disjunct is dead (the env var is gone). The third disjunct only applies to `RADIOBOX_ASR_FALLBACK=gemma_text` now (the test opt-in); the production `error` fallback short-circuits before any LLM call.
- Line 112: a scenario `AND` clause still says `AND RADIOBOX_ASR_ENABLED=true`.

These are spec-text-only references. The code already behaves correctly
(unconditional `voice.asr` span; `voice.intent` only fires on the gemma
path that's now narrower).

## What to do

Open a small OpenSpec change (likely `tasks` + a delta to
`latency-observability` only) that rewrites the three locations above to
reflect the new world:

- `voice.asr` — unconditional on every `/listen`.
- `voice.intent` — emitted when a skill's scoped LLM call OR the aggregator
  LLM call runs (i.e. anything that reaches `ollama::chat`). NOT emitted
  for regex-claimed turns that skip the LLM, and NOT emitted for
  ASR-unreachable + `RADIOBOX_ASR_FALLBACK=error` turns (those return 5xx
  before reaching the router).
- Drop the `AND RADIOBOX_ASR_ENABLED=true` scenario clauses.

## Out of scope

- Adding new spans. The set is fine; only the emission-condition prose is
  stale.
- Re-validating against the production code — already verified end-to-end
  via `make test-from-scratch-deployment` and live Pi/UTM smoke under
  `remove-voice-intent-audio-path`.

## Related

- `openspec/changes/remove-voice-intent-audio-path/` (the parent change
  that removed the flag).
- Memory `project_voice_audio_refusal` — slated for deletion on archive
  of the parent change.
