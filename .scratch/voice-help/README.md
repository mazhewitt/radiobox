# Voice help — "what can you do?" / "how do I…" issue series

Source: explore session 2026-07-21/22. Today a help question falls into the
no-route path and gets "Sorry, I didn't get that." (`listen/mod.rs:637`).
Goal is the **teaching** side ("how do I set multiple timers?"), not just a
capability list. The central design question — can prod Gemma (nvfp4,
think:false) be trusted to produce help answers — is answered empirically by
issue 01 before any surface work lands.

Trust model settled in the explore session: **trust Gemma to classify,
be suspicious of it composing, never let it recall.** Help content is always
human-authored; Gemma's job ranges from topic selection (safe) to grounded
composition over authored docs (must be eval-proven).

## Priority order and gates

| # | Issue | Gate to pass before it lands |
|---|-------|------------------------------|
| 01 | [Spike: Gemma trust eval for help answers](01-spike-gemma-help-eval.md) | none — this *is* the gate for 02/03. Human reviews the verdict. |
| 02 | [Help skill: `help(topic, subtopic)` + authored subtopic docs](02-help-skill-subtopic-retrieval.md) | G1: 01 shows ≥~90% correct topic/subtopic classification. G2: corpus replay shows no regression on existing intents (turn-stealing check). |
| 03 | [Grounded compose fallback for long-tail questions](03-grounded-compose-fallback.md) | G3: 01's closed-loop fidelity check passes (every taught phrasing re-parses); latency fits the turn deadline. Ships behind a config flag. |
| 04 | [No-route teaching backstop](04-no-route-teaching-backstop.md) | G4: 02 landed; confident-wake gating preserved (no help spam on false wakes). |

## Sequencing rationale

01 is cheap (~an hour, offline, laptop Ollama mirroring prod pin) and
de-risks everything else. 02 is the zero-trust core: retrieval-only, all
spoken text human-authored, expected to cover ~80% of real questions.
03 only exists if the eval says grounded generation is faithful — if G3
fails, 03 becomes wontfix and 02's "nearest subtopic" fallback is the
long-tail answer. 04 converts the worst-UX failure mode (off-menu request
sounds like an ASR failure) into a teaching moment, but must not weaken the
low-confidence-wake silence rules.

Promotion path per `docs/agents/issue-tracker.md`: 01 runs directly from
here; 02 should promote to an OpenSpec change (new capability spec —
`voice-help` or similar under `openspec/specs/`); 03/04 promote after their
gates pass.

## Open questions (park here, resolve during 02's design)

- Follow-up window after a help answer ("want to hear about managing
  timers?") via the continued-conversation surface — in 02's scope or later?
- Static top-level overview as a pre-baked canned WAV (`canned_lookup.rs`)
  vs always Piper TTS.
- Whether help docs live beside each skill's prompt fragment (same
  registration seam, `system_prompt_fragment()` + new `help_fragment()`) —
  strongly implied, confirm in design.
