# Preroll captures pre-pause radio audio when wake fires during playback

Status: done — closed 2026-05-17 by `wire-xvf3800-mic` Task 5.4.
The ReSpeaker XMOS XVF3800's on-chip AEC subtracts the kitchen
speaker's playback from the mic stream. With Radio 4 playing at full
volume on the A10 MkII W, "hey jarvis stop" captured cleanly in
1.28 s of mono 16 kHz audio with no radio content in the WAV or the
ASR transcript ("my job is stop." — mishear at the wake preamble,
not radio bleed). Action classified as `stop`, BBC stop fired.

Artefacts:
- [`2026-05-17_stop_during_radio.wav`](./2026-05-17_stop_during_radio.wav) — the dispatched capture.
- [`2026-05-17_stop_during_radio.json`](./2026-05-17_stop_during_radio.json) — orchestrator activation metadata (ASR transcript, intent, routing, outcome).

No tuning of `AUDIO_MGR_SYS_DELAY` was needed; the role's default
baseline values (delay=12, ref_gain=8.0) handled the A10 + 3.5 mm
cable round-trip latency out of the box.

## Symptom

When the resolver is playing audio (e.g. Radio 4) and the user says
"hey jarvis ...", the dispatched WAV contains a substantial bleed of
radio audio that pollutes the ASR transcript. Direct evidence from
UTM, 2026-05-12T19:08:06:

```
transcript_len=32 transcript=600 and 10. hey, java. it's day.
```

The user said "hey jarvis" while radio was playing. The transcript
shows the radio's content ("600 and 10", "it's day") merged with the
wake phrase ("hey, java" — j-word mis-hearing). The LLM/strip can
deal with the wake phrase pollution, but the radio context bleeding
in throws off the dispatch.

## Why software can't fully fix this

Two windows of bleed:

1. **Preroll (`T - PREROLL_MS` to `T`)**: 1500 ms of pre-wake audio,
   captured BEFORE the wake-detect ever happens. By design, this
   exists to include the wake phrase. With radio playing, those
   1500 ms are mostly radio. We could shrink the preroll
   dynamically when playback is active (down to ~250 ms — enough
   to bridge wake-to-capture-open), partially mitigating this.
   That fix was prepared in unified-barge-in but reverted: it's a
   half-measure that doesn't address the bigger issue (see below).

2. **Post-wake live capture (~50–200 ms after `/listening/start`
   resolves)**: even after mpv pauses, the ALSA output buffer holds
   in-flight samples that drain into the mic loop for ~100–200 ms.
   No amount of software preroll-shrinking can clean this — it's
   live mic audio after pause.

The proper fix is hardware AEC: the ReSpeaker XVF3800 (per memory
`project_hardware_respeaker_xvf3800`) has an AEC reference input
that, when fed the resolver's output stream, can subtract the radio
audio from the captured mic stream. The `wake-word-loop` spec
asserts this requirement (see "AEC reference stream includes
post-duck playback level"), and Slice 9 (XVF3800 wiring) is the
change that satisfies it.

## What we shipped instead

The unified-barge-in change ships the differentiated-preroll
infrastructure (Config has `RADIOBOX_WAKE_PREROLL_MS` env), the
preroll-ring-buffer, and the strip-on-orchestrator path. The
software workaround was intentionally NOT applied because:

- It only addresses window 1 (preroll), not window 2 (live capture).
- The "fix" cuts off the wake phrase in the very mode (playback
  active) where it's most useful for disambiguation.
- It papers over the real architectural need (AEC ref stream).

## Next steps (when Slice 9 lands)

- Wire the XVF3800 hardware AEC reference to the resolver's
  post-duck output (per `wake-word-loop` spec).
- Re-test "hey jarvis X" while radio plays: the captured WAV
  should contain user speech + ducked-music residual at the
  XVF3800's AEC noise floor, ASR transcribes cleanly.
- Close this issue with the validation transcript.

## Related

- `wake-word-loop` spec, "AEC reference stream includes post-duck
  playback level" requirement
- `openspec/changes/unified-barge-in/design.md` D7
- Slice 9 (XVF3800 wiring)
