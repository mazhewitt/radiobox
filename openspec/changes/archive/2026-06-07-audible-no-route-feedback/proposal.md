## Why

When a wakeword turn produces no route — no closed-vocab skill claims it and the LLM aggregator picks no tool — the orchestrator stays **silent** by design. `suppress_wakeword_no_toolcall_error_for_source` (in `http/listen.rs`) swallows the error TTS so accidental wakes (kitchen chatter, the radio, "Jarvis" said in conversation) don't make the box blurt an apology all day. The cost is that a *genuine* miss — the user deliberately addressed Jarvis with a real request that wasn't understood, or a real command that ASR garbled — also gets nothing back, so the user is left wondering whether the box even heard them.

We want to give that audible "Sorry, I didn't get that" feedback on the genuine misses while keeping the false-wake quietness. The satellite already sends `wake_confidence` on every `/listen` turn (it is recorded but never used for a runtime decision); a confident wake is a strong signal the user actually addressed the box. This is a Phase 2 orchestrator change, deployment targets Pi (prod) and UTM (dev); no content tiers involved.

## What Changes

- On a wakeword turn that falls through to the LLM aggregator and produces `NoToolCall` (gemma replied with prose / no tool), speak a short apology ("Sorry, I didn't get that") via the existing `speak_error()` Piper path **when the wake was confident enough**.
- Gate the spoken feedback on `wake_confidence >= RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE` (new env var, default `0.80`).
- **Fail-open** when `wake_confidence` is absent (CLI / push-to-talk `source`, or an older satellite build that omits the field): speak.
- Non-wakeword sources (`source != wakeword`) always speak — a button press / CLI invocation is unambiguously deliberate.
- Below-threshold wakeword misses stay **silent**, preserving today's behaviour for accidental wakes.
- The `stripped_empty` wake-only path (transcript is just the wake phrase) is **unchanged** — it keeps its existing late-boop short-circuit and never reaches this decision.

## Capabilities

### New Capabilities
<!-- none -->

### Modified Capabilities
- `speech-understanding`: the "Graceful handling of unresolvable utterances" behaviour gains a confidence-gated spoken-feedback rule for the wakeword no-route case. The current blanket suppression of wakeword no-tool error TTS is replaced by the confidence gate.

## Impact

- **Code**: `crates/radiobox-orchestrator/src/http/listen.rs` — `suppress_wakeword_no_toolcall_error_for_source` gains a `wake_confidence` argument and threshold check; `wake_confidence_f32` (already parsed) is threaded into the decision. Existing `speak_error()` / `finalize_listen_error` path reused — no new canned asset.
- **Config**: new `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE` env var (default `0.80`), surfaced via `config.rs` and `group_vars` for Pi + UTM. Env-only change → re-render + `systemctl restart` to take effect (no from-scratch deploy).
- **Caveat / follow-up**: `0.80` is an unvalidated guess — `wake_confidence` did not exist when the activations corpus was captured (all 62 records have it null), so the threshold cannot be backtested. Retune from fresh captures after deploy.
