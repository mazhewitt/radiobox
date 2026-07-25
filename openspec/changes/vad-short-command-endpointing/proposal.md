# Proposal: VAD-endpointed capture rescues boundary-straddling short commands, and a double no-speech bail speaks a cue

## Why

`.scratch/voice-reliability/02-vad-short-command-endpointing.md`, triaged
2026-07-24 as cluster F1/F8/F9 of the "frustrating day" audit
(`.scratch/archive/voice-turn-failures-2026-07-24/README.md`): three real
commands on 2026-07-24 died with `vad_speech_ms=0,
vad_no_speech_bailed=true` in BOTH `wake.capture` and
`wake.capture_after_boop`, despite the words being clearly audible in the
spooled wake clips:

- `911ce25a` 17:56:46 — "Jarvis, resume" ignored, user retried twice.
- `0b112f9a` 18:23:24 — "Jarvis, stop" ignored **while a phantom timer was
  chiming** — the worst UX of the day.
- `4acf1229` 18:35:34 — almost certainly "stop playing" ignored (a retry 11
  s later worked).

### Root cause, established by replaying the real capture/VAD path against the corpus

`satellite/tools/replay_vad.py` (new, this change) feeds each clip's
post-preroll audio through the REAL `vad_endpointed_capture` with the
production config defaults (`vad_threshold=0.5`, `vad_no_speech_ms=500`,
`vad_min_speech_ms=200`, `vad_tail_ms=300`), chunked exactly the way the
live capture loop chunks. All three failing clips reproduce the bail.

Per-chunk VAD probability traces (see the change's task notes) show the
mechanism precisely: for `911ce25a` and `0b112f9a`, the command's speech
energy is mostly or entirely inside the **preroll** span (before the
wake→capture handoff), decaying across the boundary into the live capture
window. The live capture VAD (`vad`, a persistent `SileroVoiceActivityDetector`
reset right before window 1 opens) is a **stateful, recurrent** model — probed
cold at the exact moment speech is already mid-decay, it scores that
continuing speech far lower than it would mid-stream. Measured on
`0b112f9a`'s real audio: the first three post-wake chunks score
0.94/0.83/0.56 when the VAD has been primed with the preceding preroll audio,
vs. 0.08/0.07/0.02 cold-started on the SAME audio — nowhere near
`vad_threshold=0.5`, and even the primed run (96 ms) doesn't reach the 200 ms
`vad_min_speech_ms` consecutive-speech gate on its own.

`4acf1229` is different: its preroll shows a real but weak speech run
(~160-190 ms, peak probability ~0.7) that ends **before** the boundary — by
the time capture opens the utterance has already finished and decayed to
silence in both the preroll tail and the live window. No VAD-side evidence
survives to rescue it from the recorded clip; see "What doesn't fix
`4acf1229`, and why" below.

### Why cold-starting the VAD at window 1 is a bug, not just a threshold choice

`run_loop`'s persistent `vad` object is `.reset()` after every previous use
(or warmed-then-reset once at startup) and never touched again until the
next window 1 opens — even though the SAME physical audio stream was
continuous. This throws away real acoustic momentum for any utterance that
was already in progress. Priming the VAD with the actual preroll audio
right before window 1 opens — instead of resetting — restores the
probabilities the VAD would have produced running continuously, which is
what the hardware microphone actually captured.

## Decision

Two independent, composable mechanisms, both scoped to window 1 only
(`wake.capture` — never the after-boop second window or the no-wake
follow-up window, which have no preroll) AND to `alsa` input mode only.
Fixture mode has no real preroll ring buffer semantics (no continuous mic
stream feeding it, no `/listening/start`, no boop) — the fixture WAV
happens to also flow through the same `PrerollBuffer.append` call, but
letting either mechanism act on that incidental content would make the
existing "late-boop suppressed in fixture mode" behaviour depend on
whatever happens to be in the fixture audio rather than being determined
cleanly by `cfg.input_mode`. Both mechanisms are therefore gated behind
`if cfg.input_mode == "alsa":` in the driver; fixture-mode window 1 is
byte-for-byte unchanged by this proposal.

1. **`prime_vad_with_preroll`** (new function, `satellite/src/wakeword.py`):
   feeds the preroll slice through the SAME `vad` instance window 1 is
   about to use, right before the live capture loop starts, with no
   `vad.reset()` in between. Default on
   (`vad_prime_from_preroll: bool = True`, env
   `RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL`, escape hatch only).
2. **`preroll_tail_has_speech`** (new function): an independent,
   throwaway-VAD check of whether the last `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS`
   (default **96 ms**) of the preroll was continuously at/above
   `vad_threshold`. When true, window 1's `vad_endpointed_capture` call is
   made with `min_speech_ms=0` ("any chunk counts") instead of the
   configured `vad_min_speech_ms` (default 200) — the sustained-speech
   evidence that gate normally requires live was already supplied by the
   preroll.

Neither mechanism changes any of the three spec-pinned VAD window defaults
(`RADIOBOX_WAKE_VAD_NO_SPEECH_MS=500`, `RADIOBOX_WAKE_VAD_TAIL_MS=300`,
`RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS=3000`) — those stay exactly as
spec'd. `vad_min_speech_ms`'s default (200) is also unchanged; only window
1's specific per-call override, gated on preroll-boundary evidence, is new.

Both mechanisms are pure/testable: `preroll_tail_has_speech` and
`prime_vad_with_preroll` take plain arrays and a VAD instance, no I/O, unit
tested in `tests/test_wakeword_preroll_boundary.py` with synthetic
tone/silence audio (real speech clips can't go in the repo).

### Double no-speech bail now speaks "I didn't catch that"

Direction 3 of the issue, and a longstanding gap the spec's "Late-boop cue
and boop-then-listen second window" requirement calls out explicitly today
("the service SHALL log `wake.no_speech_after_boop` and return to
wake-listening" — silent). A user who heard the late-boop's "go ahead, I'm
listening" promise and then got nothing deserves to be told the box gave
up, not left wondering if it's still listening. On the terminal give-up
branch (both windows bailed), the satellite now plays
`sounds/canned/i-didnt-catch-that.wav` on the canned-ack sink —
fire-and-forget, same failure tolerance as the boop (missing WAV → WARN,
never crash), and naturally silent in `fixture` mode (the second window is
never opened there, so this path is unreachable in fixture mode by
construction — no separate silencing logic needed).

The WAV already exists, committed and baked (`sounds/canned/
i-didnt-catch-that.wav`, manifest entry under `[timers_fixed]` from the
2026-05-10 voice-timers change, left orphaned when that change's pre-parser
reject path was superseded by Gemma-tool dispatch — see `openspec/specs/
spoken-response/spec.md`'s note on it). No new baking or manifest changes
needed; this change re-activates an already-shipped asset for a new call
site.

## Corpus replay: before / after, all 30 clips

`RADIOBOX_CLIP_CORPUS_DIR=<local clips dir> uv run python
tools/replay_vad.py --corpus-dir "$CLIPS"` (2026-07-24 corpus, 30 clips,
local session-only per the corpus privacy posture — never committed).

| turn (label) | before: speech_seen | after: speech_seen | boundary_speech |
|---|---|---|---|
| `911ce25a` (**target**, "Jarvis, resume") | False (bail) | **True** | True |
| `0b112f9a` (**target**, "Jarvis stop") | False (bail) | **True** | True |
| `4acf1229` (**target**, "stop playing") | False (bail) | False (bail, unchanged) | False |
| `0076c6fd` (contrast, "java stop") | False (bail)* | **True** | True |
| `a24b3580`,`c18f4951`,`2c920c16`,`5b7b355c`,`a647afb8`,`8371d0e1`,`d6b84a4c`,`9ab74a74`,`0b15e7a1`,`f8c9b2e6`,`46b8ec0c`,`7b0e8e83` (already-passing real commands, 12 clips) | True | True (unchanged) | — |
| `4472e635`,`a25df7b3`,`98ded363`,`0943d282`,`613149f3` (false-wake corpus, 5 of 6) | False (bail) | False (bail, unchanged) | False |
| `7b0e8e83` (false-wake corpus, 1 of 6 — "I am Gonzalo Caboto") | True (already dispatches — real speech, not VAD's decision) | True (unchanged) | False |
| `9b6bf646`,`74907a9e`,`edf8a90e` (bare "Jarvis"/"Hey Jarvis", 3 of 5) | False (bail) | False (bail, unchanged) | mixed |
| `eb87a8c3`,`cdbef4f0` (bare "Jarvis"/"Hey Jarvis", 2 of 5) | False (bail) | **True (flips to dispatch)** | True |

\* `0076c6fd` was recorded in the triage evidence as "passed VAD in prod" —
this replay of window 1's own audio shows it bailing on window 1 under
today's code (its trailing speech run is only 128 ms into the live window,
below the 200 ms gate); it likely succeeded via the after-boop second
window in the real turn. Either way, this change makes window 1 itself
correctly recognise it — a strict improvement, not a regression.

**False-wake corpus: 0/6 regression**, unconditionally — every one of the 6
known false-wake clips has zero VAD-positive chunks anywhere in its
post-wake capture (confirmed by direct measurement), so relaxing window
1's min-speech gate has nothing to latch onto regardless of the preroll's
`boundary_speech` classification (`613149f3`, the one false-wake clip with a
sustained mid-preroll speech run, does NOT touch the boundary — its speech
ends ~130 ms before the wake→capture handoff — so `boundary_speech=False`
for it too).

**Known, accepted trade-off: 2 of 5 bare-wake-only clips flip from silent
give-up to a real dispatch, with a traced (not hand-waved) downstream path.**
`eb87a8c3` and `cdbef4f0` (both "Jarvis."/"Hey, Jarvis." with nothing
following) now pass window 1, because the acoustic signature of a wake
word's own trailing decay across the boundary is — provably, not just
empirically — indistinguishable from a real command's decay using
amplitude/duration alone (see "What doesn't fix `4acf1229`" for the proof).

**Rejected mitigation: scoping the relaxed-gate acceptance tighter (require
>= N ms of window-1 speech).** The replay's own numbers rule this out: the 3
target clips' window-1 `speech_ms` after priming are `911ce25a`=32,
`0b112f9a`=96, `4acf1229`=0 (still bails, unfixed); the 2 flipping bare-wake
clips' are `cdbef4f0`=32 and `eb87a8c3`=96 — **exact ties**, not close
values. Any minimum-speech-ms threshold that keeps `911ce25a` (32 ms) fixed
also admits `cdbef4f0` (32 ms); any threshold that keeps `0b112f9a` (96 ms)
fixed also admits `eb87a8c3` (96 ms). There is no daylight between the two
groups on this axis, so this mitigation is not available — same shape of
result as "What doesn't fix `4acf1229`" below, one level up.

**What actually happens to a flipped bare-wake dispatch, traced through the
orchestrator (not hand-waved):** the dispatched WAV contains only the wake
phrase. ASR transcribes it, the wake-phrase strip removes it, and the
orchestrator's `/listen` handler reaches `short_circuit_empty_turn`
(`crates/radiobox-orchestrator/src/http/listen/mod.rs:45-96`, invoked per
`crates/radiobox-orchestrator/src/http/listen/mod.rs:275-293`'s
`StrippedEmpty` branch): it POSTs the satellite's `/play-canned/boop`
(fire-and-forget), calls `state.conversation.complete(...)`, records a
`Success` activation, and returns `{"stripped_empty": true}` — ending the
turn immediately. **Net effect versus today:** the user still hears exactly
one boop (same cue, satellite-driven today vs. orchestrator-round-tripped
after the flip) — but the ASR round-trip is now on the critical path before
that boop plays (added latency, today's local boop is immediate), and
**the after-boop second window never opens** (`short_circuit_empty_turn`
ends the turn outright rather than falling into
`decide_after_first_window`'s `OPEN_SECOND_WINDOW` branch) — so a user who
paused mid-sentence after "Jarvis" and was about to continue loses the 3 s
second-window chance to be heard, and the double-bail's new spoken "I didn't
catch that" cue (decision 2 above) never fires for this path either, since
that requires reaching window 2's give-up branch. This is a real, measured
regression in mechanism (one boop + turn-ends, replacing local-boop +
patient second-window), NOT the "spoken error" originally hand-waved here.
`9b6bf646` and `74907a9e` do NOT flip (their post-wake capture has zero
VAD-positive chunks even after priming, so the relaxed gate has nothing to
latch onto, exactly like the false-wake corpus) — only the subset of
bare-wake utterances whose trailing decay happens to leave >=1 chunk above
threshold in the live window are affected. Flagged as a candidate follow-up
if it proves noisy in the field; not blocking this change, since the
acceptance criteria's "false-wake set" is specifically the OpenWakeWord
mistrigger corpus, which is unaffected.

## What doesn't fix `4acf1229`, and why (investigated, not swept under the rug)

The corpus data proves no VAD-amplitude/duration-based preroll-evidence rule
can rescue `4acf1229` without ALSO regressing the false-wake corpus:
`4acf1229`'s preroll speech run is ~160-190 ms (peak ~0.7 probability);
`613149f3` (a genuine false-wake clip — household speech unrelated to
"Jarvis", per `.scratch/archive/voice-turn-failures-2026-07-24/README.md`)
has a STRONGER, LONGER preroll speech run — ~480 ms at 0.7-0.9 probability.
Any "preroll had at least N ms of speech" rule loose enough to admit
`4acf1229`'s weaker signal (N <= 160 ms) is — by construction, since
480 > 160 — also loose enough to admit `613149f3`'s stronger one. There is no
threshold that separates them; the false-wake clip's evidence is objectively
MORE speech-like than the genuine command we'd be trying to rescue. Chasing
`4acf1229` via a whole-preroll (not boundary-scoped) evidence rule was
prototyped and rejected on exactly this basis — see the change's task notes
for the measurement.

The honest root cause for `4acf1229`: the wake detector fired late enough
that the entire ~short utterance had already finished and decayed to silence
before capture opened — both in the live window AND in the retained preroll
tail. No amount of VAD tuning recovers audio that was never retained. The
double no-speech-bail spoken cue (decision 2 above) gives the user
actionable feedback instead of silence on exactly this residual case, and
the corpus's own evidence shows the user's retry succeeded 11 seconds later
— the existing retry path already closes this loop in practice. A structural
fix (e.g. a longer `RADIOBOX_WAKE_PREROLL_MS`) is a candidate follow-up, not
built here — it can't be validated against this frozen corpus (the audio
simply isn't retained at the current 600 ms setting) and needs fresh
production evidence at a wider preroll.

## What Changes

- `satellite/src/wakeword.py`:
  - New `preroll_tail_has_speech(preroll_slice, *, threshold, boundary_ms,
    probe_vad=None) -> bool` — `probe_vad`, when supplied, is reset and
    reused rather than constructing a fresh `SileroVoiceActivityDetector`
    (new ONNX session) per call.
  - New `prime_vad_with_preroll(vad, preroll_slice) -> None`.
  - New `play_didnt_catch_that() -> None`, mirroring `play_late_boop`'s
    failure tolerance.
  - `Config.vad_preroll_boundary_ms: int = 96` (env
    `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS`), `Config.vad_prime_from_preroll:
    bool = True` (env `RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL`).
  - `run_loop`: constructs and warms a loop-lifetime `boundary_probe_vad`
    alongside the existing `vad`. The window-1 driver, gated behind `if
    cfg.input_mode == "alsa":`, computes `preroll_boundary_speech` (passing
    `boundary_probe_vad`) and (when `vad_prime_from_preroll`) primes `vad`
    before the live capture call; passes `min_speech_ms=0` instead of
    `cfg.vad_min_speech_ms` when boundary speech was found; new
    `wake.capture` span attr `preroll_boundary_speech`. Fixture mode is
    untouched — `preroll_boundary_speech` stays `False` and
    `window1_min_speech_ms` stays `cfg.vad_min_speech_ms` unconditionally.
  - `_run_second_window`'s terminal give-up branch: calls
    `play_didnt_catch_that()` before the existing `/listening/cancel`.
- `satellite/tools/replay_vad.py` (new): offline corpus replay harness —
  not part of the runtime image or CI, a manual investigation/tuning tool.
  Skips cleanly (no test collected) when no corpus dir is supplied; not a
  pytest module.
- `satellite/tests/test_wakeword_preroll_boundary.py` (new): unit tests for
  both new pure functions (synthetic tone/silence), `load_config` wiring,
  `run_loop` integration (relaxed gate is/isn't applied; priming IS invoked
  when enabled AND is skipped when disabled — both directions covered;
  neither mechanism fires in `fixture` mode regardless of preroll buffer
  content; `preroll_tail_has_speech` reuses a supplied `probe_vad` rather
  than constructing a new `SileroVoiceActivityDetector`), and the
  double-bail spoken cue (fires exactly once on double bail, never on a
  normal dispatch).
- `openspec/specs/wake-word-loop/spec.md`: two requirements MODIFIED — "Wake
  event triggers a VAD-endpointed capture" (new mechanism + scenarios) and
  "Late-boop cue and boop-then-listen second window" (double-bail spoken
  cue, replacing the silent-return text).

## Capabilities

### Modified Capabilities

- `wake-word-loop`: window 1's VAD-endpointed capture now primes from the
  preroll and can relax its min-speech gate on boundary-straddling speech;
  a double no-speech bail now plays a spoken "I didn't catch that" cue
  instead of returning to listening silently.

## Impact

- **Code**: `satellite/src/wakeword.py` only (no orchestrator or resolver
  changes — the fix is entirely satellite-local VAD/capture logic).
  **Tests**: new `satellite/tests/test_wakeword_preroll_boundary.py`. **New
  tool**: `satellite/tools/replay_vad.py` (not shipped in the container
  image — `satellite/pyproject.toml`'s `py-modules` list is unchanged, this
  is a standalone script, not a package module).
- **No new baked asset** — `sounds/canned/i-didnt-catch-that.wav` and its
  manifest entry already exist and ship in the satellite image today
  (orphaned since the 2026-05-10 voice-timers Gemma-tool-dispatch cutover);
  this change is the first live call site to invoke `play_didnt_catch_that`
  reading it. No `make canned` re-bake needed for this change.
- **Latency**: priming window 1's VAD with ~600 ms of preroll audio (default
  `RADIOBOX_WAKE_PREROLL_MS`) adds one extra pass of Silero VAD inference
  (~20 chunks) before the live capture loop starts. Silero is lightweight
  (real-time capable well under budget even on Pi-class hardware); no
  measurable capture-open latency regression expected, but flagged as the
  reason `vad_prime_from_preroll` ships as an escape-hatch knob rather than
  hardcoded on. The independent `preroll_tail_has_speech` boundary check
  (mechanism 2) reuses a single, loop-lifetime `SileroVoiceActivityDetector`
  instance (`boundary_probe_vad`, reset — not reconstructed — before each
  wake event) rather than constructing a fresh ONNX session per wake; the
  cost this removed (session construction is meaningfully heavier than a
  `.reset()` call) is what a naive per-call `SileroVoiceActivityDetector()`
  would otherwise have added on every single wake, not just boundary-speech
  ones.
- **Rollback**: both mechanisms are independently disableable at runtime,
  no redeploy of code required, via `group_vars`/`.env.j2` value-only
  changes: `RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL=false` (disables
  priming — mechanism 1) AND `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS=0`
  (disables the relaxed min-speech gate — mechanism 2). Setting BOTH
  restores window 1 to byte-for-byte today's cold-start, un-relaxed
  behaviour (verified: with `vad_prime_from_preroll=False` and
  `vad_preroll_boundary_ms=0`, `preroll_boundary_speech` is always False
  per `preroll_tail_has_speech`'s `boundary_ms <= 0` short-circuit, and
  `window1_min_speech_ms` always falls back to `cfg.vad_min_speech_ms`).
  Setting only one of the two is a partial rollback (e.g. priming off but
  the boundary gate still relaxed based on cold-probe evidence) — not
  recommended without re-running the corpus replay against that
  combination first.
- **No deploy/infra changes** — pure in-process Python logic, both new env
  knobs default to the new (fixed) behaviour so no `group_vars` change is
  required to pick this up on next deploy.
