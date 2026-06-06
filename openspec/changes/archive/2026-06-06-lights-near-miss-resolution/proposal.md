## Why

Voice light control only succeeds on phrasings that hit an exact configured alias and an exact entry in the curated colour table. Natural near-misses fail today on two axes:

1. **Room synonyms** not in the alias list — "turn the **sitting room** lights on" (no `sitting room` alias) errors with UnknownEntity.
2. **Colour words** outside the curated ~50-entry subset. Two sub-cases:
   - Real W3C/CSS colour names with a qualifier — "set the play area lights to **light cyan**" / "**pale turquoise**" silently set plain *cyan* / *turquoise* because the subset lacked the qualified name and the matcher word-matched the bare colour (the qualifier was dropped).
   - Non-CSS words — "set the balcony lights to **banana**".

This change (a) snaps room synonyms to the closest configured zone via the warm gemma model, and (b) makes colour resolution accept the **full W3C / CSS Color-4 named set** deterministically via the `csscolorparser` crate (longest spoken n-gram wins, so "light cyan" → its own #E0FFFF), with gemma as a best-effort normaliser for genuinely non-CSS words ("banana" → "yellow").

Phase 2 (current). Targets the Mac Studio orchestrator (Rust) intent path; no satellite, VPN, or browser-tier involvement.

## What Changes

- **Zone near-miss snap**: the `control_lights_zone_set` tool schema is built from the live configured zone roster (the skill already holds `Arc<LightsRuntime>`), and the LLM is instructed to map the spoken room to the closest configured zone. "sitting room" → `living room`. No new refuse path — `find_by_canonical` stays strict and the existing spoken confirmation ("Setting the living room lights…") is the safety net.
- **Full W3C colour set (deterministic)**: `colour::resolve` now scans the spoken text for the longest run of words that names a CSS Color-4 colour (resolved via `csscolorparser::NAMED_COLORS`), so every W3C name — including qualified ones like "light cyan", "pale turquoise", "dark slate gray" — resolves to its own distinct shade and the qualifier is never dropped. A tiny `EXTRA_COLOURS` table covers household-spoken non-CSS words (amber, mint, peach) and the "see green" ASR homophone. The xy conversion is shared (`rgb_to_xy`, with `hex_to_xy` delegating to it); mirek/scene/brightness/conflict logic is unchanged.
- **Colour near-miss normalise (best-effort, LLM)**: the tool schema/prompt advertise a curated representative palette (`colour::known_vocabulary`, a subset of the now-full resolvable set) and instruct gemma to map a non-CSS colour word to the closest entry. Common words map reliably ("banana" → `yellow`); the exotic long tail is non-deterministic on gemma-e4b (see `eval-result.md`). When gemma emits a resolvable entry it resolves deterministically; otherwise `colour::resolve` returns `None` and the orchestrator gives its existing spoken refusal — never a wrong colour.
- **Picker-overlay near-miss path**: `ControlLightsSkill::dispatch` previously re-ran the regex `match_intent` on the picker route and errored on any near-miss; it now falls back to a scoped LLM call (mirroring BBC/weather) that resolves through `dispatch_lights_resolved`.
- The regex fast path stays the zero-LLM route; eval corpus gains near-miss rows so the gemma-dependent behaviour is measured.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `light-control`: colour resolution now accepts the full W3C/CSS named-colour set deterministically (qualified names like "light cyan" resolve to their own shade); zone resolution and non-CSS colour words gain an LLM-assisted near-miss path — spoken rooms snap reliably to the closest configured zone, and non-CSS colour words normalise (best-effort) while unknown colours degrade to a safe spoken refusal; the spoken confirmation reports the resolved zone/colour.
- `speech-understanding`: the `control_lights_zone_set` tool schema is assembled from the live zone roster and the known colour vocabulary (not static examples), and instructs the LLM to snap rooms and normalise colours.

## Impact

- **Code**: `crates/radiobox-common/src/skill_prompts.rs` (control_lights fragment + dynamic schema + mirror vocab), `crates/radiobox-orchestrator/src/skills/control_lights/mod.rs` (`tool_subset` builds the `zone` param from runtime; `dispatch` scoped-LLM fallback for the picker path), `crates/radiobox-orchestrator/src/skills/control_lights/colour.rs` (full-W3C resolution via `csscolorparser`, `rgb_to_xy`, representative vocabulary). **New dependency**: `csscolorparser = "0.8.3"` on `radiobox-orchestrator`.
- **Eval**: picker/aggregator corpus rows for near-miss zones and colours.
- **No change** to: colour-science math, the regex claim/fast path, Shelly/Hue backends, deployment/Ansible, or the SOPS app_key lifecycle.
- **Risk**: behaviour depends on gemma-e4b reliably snapping/normalising; semantic mapping is its strong suit (unlike arithmetic — cf. the bare-percent refusal), but it is eval-gated. The static `default_intent_*` path (CLI/eval) carries the colour vocabulary but a representative zone list, since it has no live runtime.
