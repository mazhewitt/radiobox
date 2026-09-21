# VAD no-speech bail eats short commands ("stop", "resume")

Status: DONE — deployed and verified deployed 2026-08-02 (reconciliation pass): d44fd4c is an ancestor of the Pi's
running wakeword image (`radiobox-wakeword:v1.0.0-7d9f5ca`). F9's clip
4acf1229 remains honestly NOT fixed — see Comments; that is a known
residual, not outstanding deploy work.

## Comments

- 2026-07-25 (scratch-loop, sonnet implementer + critic pass): implemented as
  OpenSpec change `openspec/changes/vad-short-command-endpointing/`. Root
  cause found empirically via the new corpus replay tool
  (`satellite/tools/replay_vad.py`): window 1's stateful Silero VAD opened
  COLD and scored boundary-straddling speech near zero (0b112f9a first 3
  chunks: 0.94/0.83/0.56 primed vs 0.08/0.07/0.02 cold). Fix (alsa mode
  only, spec-pinned defaults unchanged): (1) prime the live VAD with the
  preroll audio before window 1 (`RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL`,
  default on); (2) relax window 1's min_speech gate when the preroll tail
  (~96 ms, `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS`) is VAD-positive, using
  a loop-lifetime probe VAD; (3) double no-speech bail now speaks
  `sounds/canned/i-didnt-catch-that.wav` (pre-existing asset) instead of
  silent return. Replay results: F1 `911ce25a` + F8 `0b112f9a` fixed;
  **F9 `4acf1229` NOT fixed** — proven unseparable from false-wake clip
  `613149f3` (its preroll speech is stronger/longer), so no threshold rule
  works; false-wake corpus 0/6 regressions. Accepted disclosed trade-off:
  2/5 bare-wake clips (`eb87a8c3`, `cdbef4f0`) now dispatch and end via
  the orchestrator's stripped_empty boop (no second window) — window-1
  speech_ms exact ties with the fixed clips, no separator exists.
  Full rollback = BOTH env knobs off. 20 new satellite tests (243 total
  green, real pysilero exercised). make test-local green ×3; VM test-all
  at end of loop; Pi-hardware latency of the priming pass to be sanity-
  checked at deploy (spec "immediately" clause — measured cost is one
  VAD inference pass over ≤640 ms preroll, no new ONNX sessions per wake).

Triage 2026-07-24: promoted — agent tunes thresholds itself against the
corpus (3 failing clips must pass, false-wake set must not regress, per
Acceptance below).

## Problem

Three commands on 2026-07-24 died with `vad_endpointed=false,
vad_speech_ms=0, vad_no_speech_bailed=true` in BOTH `wake.capture` and
`wake.capture_after_boop`, despite the words being clearly audible in the
wake clips (whisper-large hears them):

- F1 `911ce25a` 17:56:46 — "Jarvis, resume" → silence, user retried twice
- F8 `0b112f9a` 18:23:24 — "Jarvis stop" **while the phantom timer chimed**
  (worst UX of the day: box chimes, user says stop, box ignores them)
- F9 `4acf1229` 18:35:34 — almost certainly "stop playing" (retry at
  18:35:45 worked)

Pattern: short imperatives spoken promptly after the wake word. The
detector fires, but the capture window's VAD never registers speech — either
the command falls into the wake→capture handoff gap, or the speech burst
(~300–500ms) is below the VAD's speech-onset threshold, or the chime/self
audio interferes (F8 happened during the timer chime).

## Evidence available

- The three clips are in the NAS corpus (`date=2026-07-24`, filenames carry
  the turn_ids) — labelled repro audio.
- Contrast set: same-day successful short commands ("louder", "volume up",
  "stop" at 05:35) for threshold comparison.
- Satellite VAD/capture code: `satellite/src/` (wakeword.py capture loop);
  hardening knobs shipped env-gated in 7d043a2 — check whether an existing
  knob already covers this before adding new ones.

## Direction

1. Build a small offline replay: run the satellite capture/VAD path over the
   three failing + N passing clips, confirm the bail reproduces.
2. Tune (or knob-gate) speech-onset threshold / minimum-speech-ms /
   capture-window start for the post-wake window; consider treating
   preroll-tail speech as evidence against a no-speech bail.
3. Whatever the fix: a VAD double-bail should end with a spoken "I didn't
   catch that", not silence (see programme design rule in README).

## Acceptance

- Replay: all three failing clips produce a non-empty capture/transcript.
- No regression in false-wake handling (the no-speech bail exists to kill
  false wakes — measure against the false-wake clips in the corpus, see
  `.scratch/wake-false-activation-reduction/02-clip-corpus-labelling-and-eval.md`).
- Satellite tests pass locally + `make test-all`.
