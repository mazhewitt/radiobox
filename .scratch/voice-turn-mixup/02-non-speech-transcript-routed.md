# Bug: Whisper non-speech annotations ("(beep)") are routed as real commands

Status: ready-for-human — residual 1 (satellite boop-tail suppression) **wontfix** (decided 2026-09-23, Maz: the orchestrator `non_speech` guard is enough); only residual 2 (dashboard for wake fires ≤3 s after canned-ack playback) remains — was: ready-for-human (escalated 2026-09-22, scratch-loop: two attempts failed) — was: ready-for-human (escalated 2026-09-22, scratch-loop: two attempts failed) — was: fixed (2026-07-11, orchestrator guard; deployed); residual 1 **ready-for-agent** (decided 2026-09-22, Maz: build the satellite boop-tail suppression); residual 2 (dashboard check) stays ready-for-human — was: fixed (2026-07-11, orchestrator guard; deployed) — two residuals stay open here (re-triaged 2026-09-13, `ready-for-human`): satellite-side boop-tail suppression in `boop_then_listen`, and a dashboard check for wake self-triggers right after canned-ack playback. Neither has been re-reported since; decide whether they are worth doing.
Priority: high
Reported: 2026-07-08
Reporter: mazda (prod incident, turn `6ca378f0-ea8a-4695-9b7d-7074770c8d76`)

## Symptom

While "play radio 4" was still resolving, a second wake fired (0.992).
No speech followed, so the satellite played the listening boop and captured
what came next — 352 ms of audio that Whisper transcribed as literally
`(beep)`: the box heard its own prompt tone. The pipeline then treated
"(beep)" as a command: the classifier routed it to the **bbc** skill with
0.97 confidence, the scoped intent LLM call failed (`ok:false`, 857 ms),
and the box spoke a ~4 s error message right as Radio 4 was starting.
This is the core of the "commands got mixed up" experience.

## Evidence (Loki, 2026-07-08 05:12:39–05:12:46 UTC)

```
wakeword  wake detected model=hey_jarvis confidence=0.992 capturing 4000 ms
wakeword  wake.no_speech model=hey_jarvis confidence=0.992 no_speech_ms=500
wakeword  wake.boop_then_listen_dispatch speech_ms=352
orch      [listen] post-ASR transcript ready raw_transcript=(beep) stripped=false
orch      [router] hybrid: classifier confident picker_pick=bbc confidence=0.9745
orch      span voice.intent ok=false dur_ms=857
orch      span orch.tts.confirm dur_ms=4244   <- spoken error over the radio start
```

Satellite span: `stage=wake.capture_after_boop vad_speech_ms=352`.

## Root cause (two layers)

1. **No non-speech transcript guard.** Whisper emits bracketed non-speech
   annotations — `(beep)`, `(music)`, `[BLANK_AUDIO]`, `(door slams)` etc.
   Nothing between ASR and the picker discards a transcript that is *only*
   such an annotation, so it flows into routing where the classifier
   assigns nonsense-high confidence. (`wake_phrase.rs` already handles the
   related "whisper hallucinated prefix" case for wakeword turns — this is
   the whole-transcript analogue.)
2. **The box hears its own boop.** The boop-then-listen capture opened in
   time to record the tail of the boop itself (`vad_speech_ms=352` matching
   the tone). AEC didn't remove it — the boop is short and the capture
   window opens concurrently. Guard 1 makes this harmless, but a
   satellite-side mute-during-boop (or discard of the first N ms after
   boop playback) would stop the wasted turn entirely.

Secondary observation, worth tracking here: the 0.992-confidence wake at
05:12:39.774 fired ~3 s after the satellite played the `will_do.wav`
deferred ack — possibly a self-trigger off the box's own ack audio. One
occurrence isn't proof; check the wake-confidence dashboard for wakes
clustered just after canned-ack playback before treating it as real.

## Recommended fix

- Orchestrator, post-ASR in `http/listen.rs`: after wake-phrase handling,
  normalise and test the transcript against a non-speech annotation
  pattern (fully bracketed/parenthesised content, case-insensitive, plus
  `[BLANK_AUDIO]`). If nothing remains, treat it exactly like the existing
  `stripped_empty` path (no routing, no LLM call, late-boop/no-op), with a
  distinct log marker (`asr.non_speech_discarded`) so it's countable in
  Loki.
- Satellite (follow-on, can be a separate change): suppress capture of the
  boop tail in the `boop_then_listen` path.

## Test surface (TDD)

- Failing test first, `tests/http_listen.rs`: stub ASR returns `(beep)` →
  assert no skill is routed, no intent LLM call, response mirrors the
  `stripped_empty` shape.
- Table-test the guard: `(beep)`, `(music)`, `[BLANK_AUDIO]`,
  `(beep) (beep)` → discarded; `play radio 4`, `(beep) play radio 4` →
  kept (annotation-prefix stripped or passed through — decide and lock).
- `make test-local`, then `make test-all`.

## Comments

- **2026-09-22 (scratch-loop, escalation):** Two unattended loop attempts at residual 1 (satellite boop-tail suppression) both failed. In each attempt the implementer returned null: no output — no diff, no test run, no explanation. Nothing was committed either time and the working tree was restored to clean. Escalated to ready-for-human; a human needs to either implement the boop-tail suppression directly or narrow the task before re-queueing.

**2026-07-11 — orchestrator guard FIXED.** New `non_speech::scrub` module
(`crates/radiobox-orchestrator/src/non_speech.rs`): strips `(...)`/`[...]`
annotation segments post-wake-phrase-handling in `http/listen.rs`; a
transcript that is ONLY annotations short-circuits through the new shared
`short_circuit_empty_turn` helper (factored out of the `stripped_empty`
arm) under a distinct `asr.non_speech_discarded` log marker + span attr, so
wake-phrase-only and non-speech-only discards are separately countable in
Loki. Locked decision: mixed transcripts keep the speech ("(beep) play
radio 4" → routes "play radio 4"). Applies to all sources (wakeword,
follow_up, cli). Tests: 9 unit tests in `non_speech.rs` + e2e in
`tests/http_listen_follow_up.rs` (stub gRPC ASR returns "(beep)" → response
is the `stripped_empty` shape, nothing routed). `make test-local` green;
`make test-all` green.

Still open (do NOT close this file's remaining items):
- Satellite-side boop-tail suppression in the `boop_then_listen` path
  (guard 1 makes it harmless; this would stop the wasted turn entirely) —
  separate change.
- Dashboard check for wake self-triggers clustered just after canned-ack
  playback (the 0.992 wake ~3s after `will_do.wav`).

- 2026-09-22 (Maz, via Claude, batch triage): **decision — build residual 1, satellite-side boop-tail suppression** in the `boop_then_listen` path (`satellite/src/windows.py`): do not feed the listening-boop's own playback tail into the second capture window — either start capture after the boop finishes plus a short settle, or discard the first N ms matching the boop duration, whichever the existing code makes cleaner. The orchestrator `non_speech` guard stays as the backstop. TDD in `satellite/tests/` (window/turn-policy tests, no audio device), then `make test-local` and `make test-all`. Residual 2 (Grafana panel for wake fires within ~3 s of canned-ack playback) is not part of this task.

- 2026-09-22 (scratch-loop escalation, residual 1 boop-tail suppression): two attempts failed; WIP reverted.
  - Attempt 1: `make test-local` RED (exit 2) on the satellite pytest leg — 3 failures in `tests/test_wakeword_health.py::TestGetHealthSnapshot` (`AttributeError: 'Config' object has no attribute '__replace__'`). Environment regression, not the change: `satellite/.venv` was recreated on Python 3.12.13 (dataclass `__replace__` needs >= 3.13; python3.13 is at `~/.local/bin/python3.13`). Fix: `uv venv --python 3.13` or use `dataclasses.replace(...)` + pin requires-python. Critic also confirmed: (a) reprompt entry kept the fixed 250 ms drain — the exact constant proven too short for the ~400 ms boop — and the orchestrator's `play_canned("boop")` only awaits the satellite's 202 ack (fire-and-forget thread), so there is no guaranteed head start; (b) `test_second_window_does_not_capture_boop_tail` cannot detect the regression (reverting to 0.25 s still passes: the fake flush/frames model no post-flush tail arrival); `test_settle_covers_the_full_boop` not parametrised over reprompt; (c) this issue's Status/comment not updated.
  - Attempt 2: critic blockers: (a) `capture.flush_capture_queue()` after the boop discards the whole 64-frame queue, including speech uttered during the cold-turn warm-up gate-wait (≤2.75 s) — breaks the accepted mitigation recorded in `.scratch/archive/wake-warmup-boop-race/01`; discard must be scoped to frames captured from boop start (timestamp) onward; (b) new test harness always stubs `warmup_gate_wait_ns` to 0, so no cold-turn gate-wait + flush test exists; (c) `test_wakeword_warmup.py::test_run_second_window_no_extra_wait_on_warm_turn` hardcodes 0.25 s and only passes because the laptop lacks `/opt/radiobox/canned/manifest.toml` — with `RADIOBOX_CANNED_DIR=sounds/canned` it gets 0.55 s; mock `late_boop_duration_s` and assert the derived formula.
  - Human decision needed: how to size the reprompt-path drain (propagate boop duration / measure round trip), and a timestamp-scoped discard design that preserves pre-boop speech. Fix the satellite venv Python first.

- 2026-09-23 (Maz, via Claude, triage Q&A): **residual 1 → wontfix.** The orchestrator
  `non_speech` guard already turns a "(beep)" capture into a silent `stripped_empty` discard
  (cost: one ASR round trip, no spoken error), no re-report since 2026-07, and both loop
  attempts showed the fix has to reach into the warm-up/boop race area
  (`archive/wake-warmup-boop-race/01`) with a timestamp-scoped discard — not worth the risk.
  Side note: the `satellite/.venv` Python-3.12 blocker from attempt 1 is gone (venv is 3.13.13
  as of 2026-09-23). Residual 2 stays ready-for-human.

