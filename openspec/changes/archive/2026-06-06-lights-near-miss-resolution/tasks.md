## 1. Expose the colour vocabulary

- [x] 1.1 Add a `colour::known_vocabulary()` (or equivalent) that returns the resolvable names derived from `NAMED_COLOURS`, `WHITE_TONES`, and the scene table — single source, no hand-copied list.
- [x] 1.2 Unit test: every name returned by `known_vocabulary()` is resolvable by `colour::resolve` (guards against drift between the list and the tables).

## 2. Build the control_lights tool schema from runtime + vocabulary

- [x] 2.1 Change `ControlLightsSkill::tool_subset(&self)` to build the `zone` parameter from `self.runtime.zones` (canonical `backend.name()` values) — enumerated in the `zone` description and/or as a JSON-schema `enum` per D1.
- [x] 2.2 Inject the colour vocabulary (from 1.1) into the `description` parameter guidance of the assembled schema.
- [x] 2.3 Update `CONTROL_LIGHTS_PROMPT_FRAGMENT` to instruct the LLM to (a) map the spoken room to the closest configured zone and (b) map a spoken colour/white/scene to the closest entry in the supplied vocabulary; add near-miss examples ("sitting room"→living room, "balcony to banana"→balcony+yellow).
- [x] 2.4 Update the static `default_intent_*` path (`skill_prompts.rs`) so the static `control_lights_zone_set` schema carries the colour vocabulary and a representative zone list (no live runtime there) — per D5.
- [x] 2.5 Unit test: the orchestrator-path schema's `zone` reflects a configured roster; the colour vocabulary in the schema is non-empty and matches `known_vocabulary()`.

## 3. Verify the resolve/dispatch path needs no logic change

- [x] 3.1 Confirm `dispatch_lights_resolved` already resolves a vocabulary `description` via `colour::resolve` and snaps a canonical `zone` via `find_by_canonical` — no behaviour change needed, only the schema/prompt now steer gemma to emit in-vocabulary values. Add a regression test exercising `dispatch_lights_resolved` with a snapped zone + normalised colour.

## 4. Eval gate (load-bearing)

- [x] 4.1 Add near-miss rows to the picker/aggregator eval corpus: zone synonyms (e.g. "sitting room"→living room, "lounge"→living room) and colour words (e.g. "banana"→yellow, "aubergine"→purple). — `crates/radiobox-voice/tests/near_miss_corpus.toml` + gate test `near_miss_lights.rs`.
- [x] 4.2 Run the eval and confirm gemma snaps zones and normalises colours at an acceptable rate; record the result. If gemma adherence is weak, revisit the `zone` enum-vs-description form (D1 open question) before proceeding. — 90% (9/10) after a prompt-strengthening pass; zones 4/4. D1 resolved: description-only. See `eval-result.md`.

## 4b. Picker-overlay near-miss path (found during UTM 5.2)

- [x] 4b.1 Fix `ControlLightsSkill::dispatch`: the picker route calls the skill's `dispatch` with an empty claim, which previously re-ran the regex `match_intent` and errored ("utterance no longer matches") on any near-miss. Now falls back to a scoped LLM call (`dispatch_scoped`, mirroring BBC/weather) that snaps zone + normalises colour into the live tool schema, then dispatches via `dispatch_lights_resolved`. Offline guard test for the scoped prompt; live verification in 5.2.

## 4c. Full W3C colour set (found during UTM 5.2 — qualifiers dropped)

- [x] 4c.1 Add `csscolorparser = "0.8.3"` to `radiobox-orchestrator`; resolve named colours from the full W3C/CSS set via `csscolorparser::NAMED_COLORS` with longest-spoken-n-gram matching, so qualified names ("light cyan", "pale turquoise") keep their qualifier instead of word-matching the bare colour.
- [x] 4c.2 Keep `EXTRA_COLOURS` for household non-CSS words (amber, mint, peach) + the "see green" homophone; share the sRGB→xy conversion via `rgb_to_xy` (`hex_to_xy` delegates). `known_vocabulary` becomes a curated representative palette (subset of the full resolvable set); resync the common mirror const.
- [x] 4c.3 Unit tests: "light cyan" ≠ "cyan", "pale turquoise" ≠ "turquoise", extras resolve; existing colour suite green.

## 5. Specs, review, verification

- [x] 5.1 `make test-local` green (unit + eval offline surface). — TS 299, Python 88, xvf gate 7, Rust suite + new control_lights/colour tests all green.
- [x] 5.2 `make test-all` (local + UTM) — deployed to UTM and exercised the real path. Verified live on UTM via `/say`: "sitting room lights on" → living room on; "balcony to banana" → balcony yellow; **"play area to light cyan" → light cyan (distinct from cyan)**; "pale turquoise" → pale turquoise; amber/light green all correct. Live testing exposed + fixed two issues (picker-overlay scoped dispatch 4b; full-W3C colour resolution 4c). test-all's lone failures (ZW6 wakeword fixture; weather bias e2e) were transient flakes — both pass on isolated re-run and are unrelated to lights.
- [x] 5.3 Critic review of the change (prompt wording, schema assembly, drift test, eval coverage) before archive. — critic subagent run; 3 blocking + 3 should-address all fixed (party-alias excluded, stable split gate, negative controls, softened zone desc, colour-wins-over-off test); worth-considering/out-of-scope acknowledged on the record.
