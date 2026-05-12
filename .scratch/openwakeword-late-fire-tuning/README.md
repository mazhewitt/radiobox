# OpenWakeWord late-fire tuning — reduce post-wake preroll dependence

Status: needs-triage

## What

OpenWakeWord (default `hey_jarvis` model) fires the detection event
AFTER the wake phrase audio ends — typically 50-300 ms after the
final phoneme. Sometimes considerably later, especially in noisy
rooms. This means short trailing commands ("hey jarvis stop") can
land entirely in the preroll window with the live capture seeing
only silence.

The unified-barge-in change shipped a "preroll-rescue" path
specifically to handle this — but the rescue exists because the
detector's latency is high. A wake model that fires within ~50 ms of
phrase end would let the live capture catch the command directly,
which simplifies the dispatch logic and reduces preroll-bleed
dependence.

Evidence (UTM and Pi, 2026-05-12): the rescue fired with
`post_wake_speech_ms` between 96 and 700 ms for "hey jarvis stop"
attempts, depending on speaking pace. That entire 96-700 ms range
is OpenWakeWord's late-fire variance.

## Why this matters

1. **Simpler dispatch**: the 4 dispatch paths exist partly to handle
   late fires. A tighter wake model could collapse paths 1 and 2
   (live-speech and preroll-rescue) into one.
2. **Better far-field**: late firing is worse at low SNR. Better wake
   model = more reliable trigger across the room.
3. **Lower latency to user-audible action**: each ms saved on
   wake-detect is a ms shaved off "wake → confirmation".
4. **Fewer "hey jarvis" mis-fires** during music: a better-trained
   model on your voice in your room would have lower false-positive
   rate. We've already seen wake fires triggered by radio audio.

## Investigation paths

### A. Threshold tuning

Today: `RADIOBOX_WAKE_CONFIDENCE=0.5` (default). Lower = fires sooner
but more false positives; higher = fires later but more reliable.
Sweep 0.3-0.7 with a small fixed-utterance corpus on each value and
measure (a) detect-to-phrase-end-ms and (b) false-positive rate over
N minutes of music playback.

### B. OpenWakeWord model variant

The default `hey_jarvis` model is the community-trained Mycroft Wake
model. Possibilities:

- **Use a different community model** — OpenWakeWord ships several;
  some are smaller/faster.
- **Train a custom "hey jarvis" model** on the user's own voice in
  the actual room. OpenWakeWord supports custom training via
  https://github.com/dscripka/openWakeWord. A few hundred recorded
  samples + augmentation typically produces a model that out-performs
  the community version for that user.
- **Switch wake detector entirely** — Picovoice Porcupine, Snowboy
  (deprecated but accurate), or a homegrown Whisper-tiny wake check
  (very accurate but ~100x the compute, probably overkill).

### C. Picking a single wake word vs multiple

Today we only have "hey jarvis". Adding "ok jarvis" / "computer" /
"jarvis" alone would change the detector's confusion matrix in
unpredictable ways — but might match more natural speech patterns.
Not strictly a latency issue.

## Measurement plan

Add a span attribute capturing the offset between OpenWakeWord's
detect event and the actual end of the wake phrase in the captured
audio. Today we have:

```
wake.capture span attrs: wake_confidence, wake_model, preroll_bytes,
  vad_endpointed, vad_speech_ms, vad_no_speech_bailed
```

Add:
- `wake_to_command_gap_ms` — time between wake-detect and the first
  VAD speech chunk in the live capture (rough proxy for "how late
  was the wake relative to phrase-end")

Over a week of activations, that distribution tells us how often
OpenWakeWord fires late enough to need the preroll-rescue. If the
median is < 50 ms, leave it alone. If consistently > 200 ms, invest
in tuning or a custom model.

## Related

- `crates/radiobox-orchestrator/src/activations.rs` — the activations
  buffer is where the `wake_to_command_gap_ms` attribute would live
- `.scratch/wake-loop-four-dispatch-paths-refactor/` — better wake
  model is the prerequisite for collapsing the dispatch paths
- `.scratch/wake-to-confirmation-latency-observability/` — feeds the
  data this issue needs to triage
