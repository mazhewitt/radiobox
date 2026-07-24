# VAD no-speech bail eats short commands ("stop", "resume")

Status: ready-for-agent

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
