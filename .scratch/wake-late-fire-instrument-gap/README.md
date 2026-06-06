# Instrument wake-to-command gap (prereq for late-fire tuning)

Status: resolved (2026-06-06) → openspec/changes/deploy-reliability-and-wake-gap-quick-wins (wakeword image with the gap span deployed to Pi)

## What

Add a single span attribute `wake_to_command_gap_ms` to the satellite
wake-loop spans (`wake.capture` and `wake.capture_after_boop` in
[satellite/src/wakeword.py](../../satellite/src/wakeword.py)).

Defined as: monotonic_ns gap between the OpenWakeWord detect event
(`wake_detect_ns`) and the first VAD chunk that exceeded threshold in
the live capture. Expressed as integer milliseconds.

Zero behavior change. One new attribute, computed from state already
threaded through `vad_endpointed_capture`.

## Why now (not blocked on anything)

It is the prerequisite for every other decision in the late-fire / wake
model tuning space ([../openwakeword-late-fire-tuning/](../openwakeword-late-fire-tuning/)).
Without this number we are guessing whether late-fire is actually the
bottleneck. With a week of real activations we will know the
distribution: median, p90, false-fire-during-playback rate.

The change is small enough to land independent of `unified-barge-in`'s
archival and independent of Slice 9 (XVF3800 / AEC). It does not touch
dispatch paths, model selection, or thresholds.

## Scope

1. In `vad_endpointed_capture`, capture the monotonic_ns of the first
   VAD chunk where `prob >= threshold`. Return it alongside the
   existing tuple (or thread via a side channel).
2. Compute `wake_to_command_gap_ms = (first_speech_ns - wake_detect_ns) // 1_000_000`
   in `run_loop` and add to both `wake.capture` and
   `wake.capture_after_boop` span attrs.
3. Wire through to the orchestrator activations buffer if it should be
   queryable later — see
   [crates/radiobox-orchestrator/src/activations.rs](../../crates/radiobox-orchestrator/src/activations.rs).

## Acceptance

- Span emits `wake_to_command_gap_ms` (integer ms) on every wake event
  where speech was seen.
- Attribute absent (not -1, not 0) when no speech was captured —
  distinguishes "no command" from "command at t=0".
- One unit test on `vad_endpointed_capture` against a fixture where
  speech starts at a known offset confirms the value matches.

## Out of scope

- Any change to wake-model behavior or threshold.
- Any change to dispatch paths.
- Building a corpus or running a threshold sweep. (Handled by the
  sibling issue once data is collected.)

## Related

- [../openwakeword-late-fire-tuning/](../openwakeword-late-fire-tuning/) — the issue this unblocks
- [../wake-to-confirmation-latency-observability/](../wake-to-confirmation-latency-observability/) — same family, different question; check before duplicating attributes
- [../wake-loop-four-dispatch-paths-refactor/](../wake-loop-four-dispatch-paths-refactor/) — downstream beneficiary; the data here informs whether paths 2+3 can collapse
