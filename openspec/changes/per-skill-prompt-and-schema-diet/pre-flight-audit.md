# Pre-flight audit — per-skill-prompt-and-schema-diet

Captured during `/opsx:apply` task 1.2 / 1.3 / 1.5. Recorded so the eval-matrix run on Mac Studio doesn't re-derive what the laptop already knows.

## Task 1.1 — `PlaybackAction` runtime enum (done in proposal phase)

[crates/radiobox-voice/src/types.rs:70-80](crates/radiobox-voice/src/types.rs#L70-L80) — seven variants with `#[serde(rename_all = "snake_case")]`. Wire values: `pause`, `resume`, `stop`, `volume_up`, `volume_down`, `next`, `previous`. No `Skip` variant.

## Task 1.2 — `PlaybackControlRequestAction` typed args

[crates/radiobox-common/src/tool_schemas.rs:21-27](crates/radiobox-common/src/tool_schemas.rs#L21-L27) — 3-variant `#[serde(rename_all = "snake_case")]` enum (`Pause`, `Resume`, `Stop`). **Must widen to 7 when the schema enum widens**, otherwise the existing `args.action` deserialisation path in [http.rs:14](crates/radiobox-orchestrator/src/http.rs#L14) breaks.

The runtime `PlaybackAction` (voice crate) and the args `PlaybackControlRequestAction` (common crate) are two parallel 7-vs-3 enums today — the args version is the schema-shape narrower projection. Widening eliminates the narrowing.

## Task 1.3 — Dispatch paths for the four new actions

**Gap A — `dispatch_playback` rejects four of seven `PlaybackAction` variants.** [crates/radiobox-orchestrator/src/skills/playback_control.rs:124-135](crates/radiobox-orchestrator/src/skills/playback_control.rs#L124-L135) — the `match action` only handles `Pause`/`Resume`/`Stop`; the fallthrough arm returns `SkillFailureKind::PlaybackFailed`. Reached today via the regex path: `PLAYBACK_PATTERNS` matches `louder` → `PlaybackAction::VolumeUp` → `dispatch_playback` errors. This is a pre-existing latent bug, not introduced by S3.

**Gap B — `execute_playback_control` only handles three actions.** [crates/radiobox-orchestrator/src/http.rs:1056-1085](crates/radiobox-orchestrator/src/http.rs#L1056-L1085) — same shape as Gap A. The HTTP/tool-args boundary type (`PlaybackControlRequestAction`) is 3-valued, so even if `args.action` deserialises a 7-valued input, it can't get past the typed enum.

**Gap C — Resolver crate has no `volume_up`/`volume_down`/`next`/`previous` methods.** `crates/radiobox-orchestrator/src/resolve.rs` exposes `pause`, `stop`, `play` (used for resume). No volume / next / previous functions exist. Implementing these would need satellite-side hooks (volume is satellite-side; next/previous depends on the current player) — a separate slice.

**Resolution.** Design.md risk mitigation explicitly allowed two options: implement the satellite-side hook in this slice, or add a graceful "unsupported on this stream" envelope. **Chosen: graceful envelope** (the smaller move; keeps S3 scoped to the parser/schema diet). The four new actions land in `dispatch_playback`, route through a new "this action is recognised but not yet implemented on the current stream" envelope, and the activations buffer records the row with `tool='playback_control'` and a structured `result` shape that the harness can recognise. Implementing real volume / next / previous becomes a follow-up slice gated by the satellite hooks.

## Task 1.5 — Ollama determinism at `temperature=0` for `gemma4:e4b`

**Status: deferred to Mac Studio handoff.** Determinism check requires a warm LLM run; the laptop cannot run the corpus reliably (see `project_dev_ollama_local.md` — laptop Ollama is usable for dev but the matrix gate runs on Mac Studio). The handoff note in this file's "Mac Studio TODO" section captures what to run.

## Mac Studio TODO (handoff)

Before running the matrix:

1. **Task 1.5.** Run `cargo test -p radiobox-voice --test eval_corpus -- --ignored --nocapture` twice back-to-back with `RADIOBOX_SKILL_PROMPTS_VARIANT=baseline` (the default). Record both pass counts. If equal → deterministic, N=1 per matrix arm. If unequal → non-deterministic, N=3 per matrix arm; pick mean and report range.
2. **Task 2.1.** The second run from task 1.5 IS the baseline number. Record `passed/total` in `eval-matrix.md`. Confirm it matches the post-S2.5 baseline (61/68 = 89.7%) within run-to-run noise.
3. **Task 2.2.** Capture `cargo test -p radiobox-voice -- --nocapture print_default_prompt` (or similar) output → `baseline-prompt.txt`. Capture the default tool JSON → `baseline-tools.json`. Both should reflect the pre-S3 state.
