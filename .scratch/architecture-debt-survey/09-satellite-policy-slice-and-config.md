# Satellite: turn_policy is a thin slice of the real policy; config has four layers and import-time env reads

Status: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: high (the project's flagship deep module owns less than it claims)

## 1. Decision logic still living in the drivers

`turn_policy.py` (151 lines, 2 functions) decides only dispatch/second-window/
give-up + tick/ack flags. Branches of the same decision tree hand-inlined
elsewhere:
- `wake_turn.py:225` — `relaxed_gate_only = preroll_boundary_speech and
  speech_ms < cfg.vad_min_speech_ms`: policy computed in the driver and passed
  in pre-digested, so `test_turn_policy.py` can never exercise the threshold.
- `wake_turn.py:150` — window1 min-speech zeroing + the `input_mode=="alsa"`
  gate on the boundary/priming mechanism.
- `windows.py:158-172` — second-window sizing and boop/gate-wait/drain
  sequencing (long tuning rationale in comments, no pure function).
- `windows.py:330-400` — the entire follow-up window state machine interleaved
  with `requests` calls.
- `dispatch.py:135` — `_declines_reprompt` (the one-hop rule) in the I/O module.
- `detect_loop.py:160-190` — arm-supersession + reprompt-vs-clarification.
- `follow_up.py:70-100` — signal precedence/validity rules.

The tell: 13 of 25 test files drive `run_loop` end-to-end (~5,300 lines of
loop-driving tests) vs 228 lines against turn_policy. The deep module isn't
where the behaviour is. Also `turn_policy.py:13-16` names `wakeword.py` as the
driver — stale since run_loop moved to `detect_loop.py` (one-line doc fix, but
it's the file held up as the model of good design). And
`dispatch._execute_dispatch` (205-260) claims to "only enact" yet branches on
`cfg.input_mode == "fixture"`, reads WAVs from disk, and re-implements
`_dispatch_and_arm` inline — mode is a hidden second input to TurnAction.

**Direction:** widen the fact set (raw speech_ms/min_speech_ms, window sizing,
follow-up outcome) so drivers pass facts not decisions; add a third pure
function for the follow-up window step; make sync-vs-async dispatch a caller-
injected function.

## 2. Config: ten settings bypass Config and are read at import time

`audio_playback.py:21,34`, `chime.py:29-43`, `canned.py:21`,
`wakeword.py:35,57`, `wake_clips.py:182-190` — ACK_DEVICE, AUDIO_OUT,
CHIME_*, WARMUP_*, CANNED_DIR are module-level constants. `warmup_enabled`
exists in BOTH `Config` (config.py:135) and `chime.WARMUP_ENABLED`, parsed
from the same env var by two parsers. Result: `test_wakeword_warmup.py` needs
68 `monkeypatch.setattr` calls for a 148-line module. `canned.py` parses
manifest.toml twice at import into two parallel views and swallows failures
with `except (FileNotFoundError, Exception): return {}`.

**Direction:** fold into Config (or a small AudioConfig) and pass it; one
manifest load with two views.

## 3. Four-layer knob definitions (the asr_timeout_ms failure mode, unfixed for ~15 knobs)

Every wakeword knob is defined in code defaults (`config.py`),
`wakeword.env.j2` `| default(...)`, `group_vars/all.yml`, and host_vars — and
they already disagree (confidence: 0.5 / 0.5 / 0.72). `group_vars/all.yml`
carries a written post-mortem of exactly this ("diverged four ways…") fixed for
one variable only.

**Direction:** drop `| default(...)` from `wakeword.env.j2` so group_vars is
the single authority for anything Ansible renders.

## 4. Test-infrastructure debt

No `conftest.py`: 13 test files each re-implement a fake wake model; ~20 build
their own Config; no autouse reset for the module-level mutable globals
(`ack._pending_ack_timer`, `follow_up._pending_follow_up`,
`audio_playback._active_epoch`, `chime._chime_*`, `warmup._warmup_*`,
`capture._capture_queue`) — cross-test leakage guarded only by convention.
Plus six copies of the `try: from span import X / except ImportError:
from src.span import X` shim, and the hand-maintained `py-modules` list in
pyproject (guard test exists, but the flat-module layout is what forces both).

**Direction:** conftest with cfg factory + fake model + autouse reset; make
src/ a real package to kill the shims and the manifest.

## 5. canned.py cue triplication

`play_canned_by_id` / `play_late_boop` / `play_didnt_catch_that` are the same
15 lines three times with per-cue `_MISSING_WARNED` globals; `ack.play_tick`
is a fourth variant with volume scaling. Only boop has an `available()` probe,
so policy can gate on one missing asset but not others.
**Direction:** one `play_cue(phrase_id, *, volume_db=0)` + `cue_available()`.
