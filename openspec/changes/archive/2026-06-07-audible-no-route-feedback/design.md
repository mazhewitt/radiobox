## Context

The `/listen` handler ([`http/listen.rs`](../../../crates/radiobox-orchestrator/src/http/listen.rs)) routes a transcript through the skill router. When no closed-vocab skill claims it, the LLM aggregator fallthrough runs; if gemma replies with prose instead of a tool call, `parse_tool_call` returns `VoiceError::NoToolCall`, which becomes a `SkillFailure` whose message contains `"did not pick any tool"`.

In the `Err(failure)` arm, the spoken-feedback decision is:

```rust
let should_speak = failure.speak_error_on_failure
    && !suppress_wakeword_no_toolcall_error_for_source(&source, &failure);
```

`suppress_wakeword_no_toolcall_error_for_source` returns `true` (→ silent) when `source == "wakeword"` **and** the message contains `"did not pick any tool"`. This blanket suppression exists to keep accidental wakes quiet (see also `spec.md:657`).

`wake_confidence` is already parsed into `wake_confidence_f32` earlier in `post_listen` and is in scope at the decision point — today it only feeds the activation record, never a runtime branch.

Constraints: solo project; prefer the simplest discriminator over a new pipeline (`feedback_no_overengineering`). Reuse the existing `speak_error()` Piper path — no new canned asset. Env-only config change (re-render + restart, no from-scratch deploy).

## Goals / Non-Goals

**Goals:**
- Speak "Sorry, I didn't get that" on a genuine wakeword miss (no route, confident wake).
- Keep accidental low-confidence wakes silent.
- Make the threshold tunable without a rebuild.

**Non-Goals:**
- Changing the `stripped_empty` wake-only late-boop path.
- Discriminating misses by transcript content or gemma's prose text (deferred — confidence is the strongest single signal and the simplest).
- A new canned-WAV asset or a non-verbal error earcon (reuse Piper `speak_error`).
- Changing CLI (`radiobox say`) exit-code behaviour for unresolvable utterances.

## Decisions

**1. Gate on `wake_confidence`, not transcript heuristics.**
The satellite's wake detector already fired; its confidence is the cheapest, most direct measure of "did the user mean to address the box." Transcript-content and prose-refusal heuristics were considered (explore phase) but are fragile and add a parsing surface for marginal gain. Confidence alone, tunable, is enough to start.

**2. Replace the boolean suppressor with a confidence-aware predicate.**
`suppress_wakeword_no_toolcall_error_for_source(source, failure)` becomes `suppress_wakeword_no_toolcall_error(source, failure, wake_confidence, threshold)`. It still keys off `source == "wakeword"` + the `"did not pick any tool"` message marker (unchanged failure-classification surface), but now suppresses **only** when the wake was below threshold. The string-marker match is retained rather than introducing a typed `SkillFailureKind::NoToolCall`, to keep the change minimal; a typed kind is a possible later cleanup.

**3. Fail-open on missing confidence.**
`wake_confidence: Option<f32>`. `None` (CLI/push-to-talk, or older satellite) ⇒ do **not** suppress ⇒ speak. Rationale: non-wakeword sources are deliberate by construction, and a missing field should never silently drop a real miss. Only a *present* confidence *below* threshold suppresses.

```
suppress = source == "wakeword"
        && message.contains("did not pick any tool")
        && wake_confidence.is_some_and(|c| c < threshold)
```

**4. Threshold via env, default 0.80.**
New `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE` parsed in `config.rs`, mirroring the `RADIOBOX_RANK_HIGH_CONFIDENCE` pattern. Default `0.80`. Surfaced via `group_vars` for Pi + UTM.

**5. Reuse `speak_error()` / `finalize_listen_error`.**
This is the same low-frequency Piper path the ASR-down case uses. Phrase: "Sorry, I didn't get that." (wording MAY be tuned in implementation, like the ASR-unreachable phrase).

## Risks / Trade-offs

- **0.80 is unvalidated** → all 62 corpus records predate `wake_confidence`, so it can't be backtested. Mitigation: env-tunable + flagged as a post-deploy retune from fresh captures.
- **Too low a threshold → box apologises at accidental wakes** (the exact annoyance the suppression was built to prevent) → Mitigation: default deliberately high (0.80); easy to raise via env.
- **Too high → real misses still silent** → Mitigation: easy to lower via env; activations now carry both `wake_confidence` and the no-route outcome, so the right value is observable.
- **Confidence semantics depend on the wake model** → if the wake model changes, the threshold may need retuning. Mitigation: env var; documented alongside `wake_model` in activations.

## Migration Plan

1. Code + config change, covered by unit tests on the suppression predicate (table of `source × confidence × threshold → speak?`).
2. `make test-local`, then `make test-all` (UTM) per project policy. Env-only deploy → `update.yml` re-renders; `systemctl restart` to take effect. No from-scratch deploy (no Quadlet/provisioning change).
3. Rollback: set `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE` very high (e.g. `2.0`) to restore total silence on wakeword no-route, or revert the commit.

## Open Questions

- Final phrase wording ("Sorry, I didn't get that" vs "I didn't catch that") — cosmetic, decide in implementation.
- Whether to later add a typed `SkillFailureKind::NoToolCall` to drop the string-marker match — out of scope here.
