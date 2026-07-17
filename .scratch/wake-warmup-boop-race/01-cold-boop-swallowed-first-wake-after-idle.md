# Cold-start ack boop races the speaker warm-up poke — first wake after idle is silently abandoned

Status: needs-triage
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
