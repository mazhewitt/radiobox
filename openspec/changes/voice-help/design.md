# Design — voice-help (retrieval-only help skill)

## Context

Help questions currently fall into the no-route apology path. The 01 spike (`.scratch/voice-help/RESULTS.md`) established the trust model empirically on the prod model pin (gemma nvfp4, think:false, temp 0, Ollama 0.30.8): classification is safe (zero turn-stealing over negative controls, 95% tool+topic), free composition is not needed for the core. This change is the zero-trust core: Gemma selects, humans author, the orchestrator speaks authored text verbatim.

All work is in `crates/radiobox-orchestrator` (plus corpus additions in `crates/radiobox-voice/tests/corpus_replay.rs`). No resolver, satellite, or deploy-structure changes; no new dependencies.

## Goals / Non-Goals

**Goals:**
- `help(topic?, subtopic?)` tool in the aggregator union, closed topic enum in the schema.
- Per-skill authored help content contributed through the skill-registration seam.
- Retrieval-only answer path via `dispatch_confirmation`; overview for bare "what can you do?"; nearest-subtopic fallback.
- Closed-loop phrasing test promoted from the spike into the permanent suite.

**Non-Goals:**
- Grounded compose for long-tail questions (issue 03, separate flagged change).
- No-route teaching backstop wording (issue 04).
- Follow-up window after help answers (continued-conversation) — deferred; the invitation sentence in the overview is plain text, not a follow-up arm.

## Decisions

1. **`help_fragment()` on the skill trait, not a central help table.** Each skill returns `Option<HelpTopic>` (topic id, spoken basics text, subtopics with spoken text + taught phrasings). The help skill assembles its topic enum and lookup table from `SkillRegistry` at boot, exactly as `LlmAggregate::from_registry` assembles prompts/tools. Rationale: the help surface structurally cannot describe a skill that isn't registered. Alternative (a static `help_docs.rs` table) rejected — it rots independently of the tool surface.

2. **Help is aggregator-only: no regex claim, not picker-advertised.** Mirrors the spike setup (help tool inside the 19-tool union) — which is the configuration the G1 numbers validate. A regex claim for "how do I…" shapes would re-introduce turn-stealing risk on question-shaped commands.

3. **Handler runs inside the aggregator dispatch, before resolver-shaped command handling.** `tool_call_to_command` (or a pre-step in `LlmFallthroughSkill::try_dispatch`) maps `help` to a lookup + `dispatch_confirmation(text)` and returns; it never enters `dispatch_resolved`. Fallback ladder: exact subtopic → topic basics → (no/unknown topic) overview. Never apologise once `help` has fired.

4. **Closed topic enum in the tool schema, subtopic as free string.** The spike showed topic selection at 100% (when help fired) with the closed set; subtopic is fuzzier (85%) and is defended by the nearest-subtopic fallback, so constraining it buys nothing and risks schema bloat. Mirrors the follow-up decider's closed-label-set taming (`follow_up.rs`).

5. **Prompt-fragment landmines applied up front**: verbatim-copy rule and anti-clarify few-shots (known nvfp4 behaviours — see `skill_prompts.rs` history), plus sharp positive/negative pairs: "can you set a timer for five minutes?" → `set_timer`, "how do I set a timer?" → `help`.

6. **Closed-loop phrasing test is an ignored-by-default integration test beside `corpus_replay.rs`** (needs a live Ollama endpoint, same discipline as existing corpus tests) **plus** a cheap offline unit test asserting doc-shape invariants (every subtopic has ≥1 phrasing, `timers/multiple` teaches only "set a new timer…" until timer-improvements/05 lands). The live check re-parses each taught phrasing through the real `default_intent_prompt()`/tool union and asserts the expected tool — this caught a real doc bug in the spike ("set another timer…" → `extend_timer`).

7. **Overview is Piper TTS for now** (plain `dispatch_confirmation`). Pre-baked canned WAV via `canned_lookup.rs` is a later optimisation; text is stable enough to promote later without spec change.

## Risks / Trade-offs

- [Aggregator prompt growth degrades existing intents] → G2 gate: corpus replay with the fragment added, per-quant against prod nvfp4 on the Mac Studio endpoint (laptop↔Studio drift of 1–2 boundary rows is known; judge on the Studio run). Rollback is trivial: don't register the skill.
- [Turn-stealing regression as prompts evolve] → negative controls from the spike ("can you set a timer…?", "how long left…?") become corpus rows so the replay gate catches drift permanently.
- ["another timer" phrasings silently extend timers] → not caused here, but help must not teach them; guarded by the offline doc-shape test until timer-improvements/05 lands.
- [Overview grows past ~15 s as skills add fragments] → overview is a single authored text owned by the help skill, not concatenated from fragments; category granularity is fixed.

## Migration Plan

Normal deploy (`update.yml` value path — no structural bootstrap). Ship: `make test-local` → G2 replay vs Studio → `make test-all` → deploy. Rollback: remove the help skill registration (one line) or redeploy previous build.

## Open Questions

- None blocking. Canned-WAV overview and help follow-up window parked in `.scratch/voice-help/README.md`.
