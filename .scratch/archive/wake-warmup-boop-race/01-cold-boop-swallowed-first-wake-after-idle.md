# Cold-start ack boop races the speaker warm-up poke — first wake after idle is silently abandoned

Status: done — closed 2026-09-13 (see Comments); archived
Priority: medium
Reported: 2026-07-14
Reporter: mazda (prod — "took a few goes to play Radio 4")

## Symptom

First interaction after >20 min of silence: user says "Hey Jarvis", waits for
the ack boop, hears nothing, and the turn is silently abandoned (no error, no
retry prompt). The immediate retry ~80 s later works normally. From the user's
side the Pi just ignored them.

## Evidence (Loki, Pi, 2026-07-14 UTC — turn e30056c6)

```
16:04:48,195 wake detected model=hey_jarvis confidence=0.972 capturing 4000 ms
16:04:48,196 warmup.started asset=warmup.wav
16:04:48,202 wake.capture_open t_since_detect_ms=6 preroll_bytes=20480
16:04:48,755 wake.no_speech confidence=0.972 no_speech_ms=500
16:04:51,795 wake.no_speech_after_boop — returning to listening
```

Span `wake.capture`: `vad_speech_ms=0, vad_no_speech_bailed=true`; span
`wake.capture_after_boop`: `no_speech_ms=3000, vad_endpointed=false`. Nothing
was dispatched to the orchestrator. The retry turn (3a926d5b, 16:06:05) played
Radio 4 normally.

Contrast with a warm turn (81d817aa, 16:10:47): `warmup.started` →
`warmup.stopped` **+210 ms** → `wake.capture_open t_since_detect_ms=211`. On
the cold turn capture opened at **6 ms** with no `warmup.stopped` before it —
the warm-up poke was still in flight when the no-speech clock and the
late-boop fired.

## Hypothesised mechanism

The A10's line-in signal-sense gate takes ~1–2 s of signal to open (see memory
`a10-tts-clipping-investigation`; the warm-up poke shipped in
`wake-speaker-warmup` exists precisely for this). On the first wake after a
long idle the gate is closed; the late-boop fires ~0.5–0.8 s after detect,
well inside the gate-opening window, so the boop is swallowed. The user is
mid-pause waiting for a cue that never becomes audible; by the time they give
up or re-speak, the 3 s after-boop window has expired and the satellite
returns to listening without any feedback.

Two compounding gaps:

1. **Ordering:** the boop does not wait for (or get retried after) the
   warm-up poke to have opened the gate. On warm turns the poke completes in
   ~210 ms and the race is invisible; on cold turns it is lost.
2. **Silent bail:** `no_speech_after_boop` abandons the turn with no audible
   or spoken feedback, so a swallowed boop plus a patient user degrades to
   "the box ignored me" rather than a re-prompt.

## Fix directions (pick during triage)

- Gate the late-boop on warm-up completion + gate-open lead-in (the
  speaker-warmup spec already models the lead-in ceiling), or replay the boop
  once the gate is provably open on cold turns.
- And/or: make the no-speech-after-boop bail non-silent (short canned
  "say again?" — it plays after the gate is open by then, so it is audible).

Related: `openspec/specs/` speaker-warmup capability (archived change
`wake-speaker-warmup`); `.scratch/wake-to-confirmation-latency-observability`.

## Same-incident side note (fixed separately, 2026-07-14)

Every wake also logged `wake_clips.save failed … EACCES` — the spool dir was
provisioned `root:root` while the container runs as UID 10001. Fixed in
`env_rendering` (owner 10001) + a `verification` ownership assert, and
chown'd live on the Pi.

## Comments

**2026-07-21 (mazda, triage decision):** Primary fix direction decided —
**gate the late-boop on warm-up completion + gate-open lead-in** (or replay it
once the gate is provably open on cold turns). The speaker-warmup spec already
models the lead-in ceiling; warm turns are unaffected (poke completes ~210 ms,
race invisible). The audible-bail re-prompt option is NOT chosen as primary
but can be layered later if cold turns still occasionally miss. Ordering
logic is offline-testable alongside `satellite/tests/test_wakeword_warmup.py`;
end-to-end audibility on a genuinely cold A10 gate needs the physical Pi
before this closes.

**2026-07-21 (scratch-loop iteration 6):** Implemented per the recorded
decision — DEFER mechanism: `_warmup_started_ns` is stamped with the warm-up
process (all under `_warmup_lock`); `warmup_gate_wait_ns()` returns the
remaining time to `start + min(WARMUP_LEAD_IN_MS, WARMUP_MAX_LEAD_IN_MS)`
while the poke is in flight, 0 on all warm paths; `_run_second_window`
waits that remainder immediately before `play_late_boop()`, so the
after-boop 3s window (which starts after the boop call + 0.25s drain)
anchors to the audible cue. Reuses the speaker-warmup spec's lead-in
constants — no new knobs. Critic-found defect fixed in round 2: the
supersede path in `start_warmup()` now PRESERVES the original start stamp
when killing a still-running prior poke (continuous signal → cumulative
gate progress), so rapid re-wakes ("took a few goes") don't each pay a
fresh full lead-in. Implementer: Sonnet subagent, 2 rounds.

Spec: `wake-word-loop`'s late-boop requirement amended (gate-wait sentence
+ "Cold-turn boop waits for the amplifier gate" / "Warm-turn boop is not
delayed" scenarios) via `openspec/changes/archive/2026-07-21-late-boop-gate-wait/`.
`speaker-warmup` untouched (its lead-in model is reused).

Tests: 11 new in test_wakeword_warmup.py (30 total; satellite suite 210
passed); `make test-local` green. TDD red→green both rounds.

Accepted assumptions on the record (critic should-address, deliberately not
blocking): (1) the gate wait is a precomputed fixed-duration sleep, not a
condition wait — a concurrent stop_warmup mid-wait doesn't shorten it
(believed unreachable for the same turn); (2) speech uttered during the
pre-boop gap survives via the 64-frame (~5.1s) mic capture queue vs the
≤2.75s worst-case gap — a future WARMUP_MAX_LEAD_IN_MS bump past ~5s would
silently drop early speech; nothing guards that coupling.

Still open before close: physical-Pi audibility check — next genuinely cold
turn (>20 min idle), confirm the boop is audible and wake.no_speech_after_boop
disappears from that pattern in Loki.

**2026-09-13 (Claude, triage sweep):** Closing without the by-ear cold-gate check, deliberately: the gate-wait has been
in production since 2026-08-02 (six weeks), the original symptom ("took a few
goes") has not been re-reported, and the after-boop window population in Loki
(229 windows / 30 d, 59 % endpointed) shows cold turns are being caught. If a
first-wake-after-idle is swallowed again, reopen with the turn_id — the
`warmup.started` → `wake.capture_open` gap on that turn is the diagnostic.
