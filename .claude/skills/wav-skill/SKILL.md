---
name: radiobox-turn-analyzer
description: >-
  Analyse a WAV recording of a RadioBox (or similar) voice interaction to measure
  turn latency and check whether TTS played correctly. Use when the user asks to
  measure voice-assistant latency, check if TTS fired / was clipped / too quiet /
  cut out, verify a wake-word→command→response→playback turn, or debug a captured
  .wav of a spoken command and its reply. Triggers on "turn latency", "did the TTS
  work", "analyse this recording", "response time", "voice turn", "clipping",
  "dropouts".
allowed-tools: Bash, Read
---

# RadioBox turn analyser

Measures a single captured voice turn and reports latency + TTS health. The heavy
lifting is a deterministic script (`analyze_turn.py`, in this skill's directory);
your job is to run it, read the JSON, look at the timeline PNG, and give a
plain-language verdict.

## What a "turn" recording contains

One recording with this structure, in order:

1. **user** — wake word + command, e.g. "Hey Jarvis, play radio 4"
2. a processing gap (near-silence) ← the response latency
3. **response** — the TTS reply, e.g. "Playing radio 4"
4. optionally: an action gap, then **content** (the resulting source audio).
   Turns like a weather ask end at the response — that's fine.

The script locates these by **energy segmentation + temporal order**, not by text
(the command "play radio 4" and the TTS "playing radio 4" are lexically almost
identical, so text can't separate them). Transcription is used only to *verify*
the TTS said the right thing and to sharpen the command-end boundary.

Phone recordings are first-class inputs: an iPhone Voice Memos **.m4a** is
converted automatically (via `afconvert` on macOS, else `ffmpeg`). A phone mic is
actually *better* than the RadioBox's own capture for playback QC — the XVF's
hardware AEC cancels played audio out of `kitchen_mic`, a phone hears the room
truth.

## Steps

1. **Confirm inputs.** You need the recording path. Pick or copy a spec:
   `turn_spec.example.yaml` (generic), `turn_spec.weather.yaml`,
   `turn_spec.play-radio4.yaml` (all in this directory). If the wake word /
   command differ, copy and edit one first.

2. **Environment.** The script needs `numpy` (+ optionally `soundfile`, `pyyaml`,
   `matplotlib` for non-PCM inputs / YAML specs / the PNG). The plain system
   python usually lacks them — run via uv:
   ```bash
   uv run --with numpy,soundfile,pyyaml,matplotlib python analyze_turn.py …
   ```
   For word-level transcript checks also install an ASR backend (`mlx-whisper`
   on Apple Silicon, `faster-whisper` elsewhere); with neither, pass `--no-asr` —
   you still get all timing and acoustic checks.

3. **Run the analyser** (from this skill's directory):
   ```bash
   uv run --with numpy,soundfile,pyyaml,matplotlib python analyze_turn.py \
       <recording.wav|.m4a> \
       --spec turn_spec.weather.yaml \
       --out  report.json \
       --plot timeline.png
   ```
   Exit code is `0` on overall pass, `1` on any failed check (handy in CI).

4. **Read the result.** Parse `report.json`. Then **Read `timeline.png`** — the
   coloured spans (blue=user, green=response, orange=content), the red dashed
   command-end line, and the annotated latencies make anomalies obvious at a glance.

5. **Give a verdict.** Summarise: the key latencies (`response_latency_ms`,
   `action_latency_ms`, `end_to_end_ms`), whether TTS fired and matched, any
   head-clipping estimate, and any failed check with its cause. Cite the numbers.

## Detecting a clipped TTS head (the "…eather, Tomorrow in Küsnacht" bug)

A missing *start* of the TTS does not fail the basic checks — it just looks like
a slightly longer latency and a shorter response, and whisper will often
hallucinate the clipped words back into the transcript. Two dedicated checks
catch it; enable one or both:

- **`--expected-response-latency-ms <ms>`** → `tts_head_latency`. Both the
  recording and the RadioBox spans measure from *command end*, so no clock sync
  is needed: take the server-side command-end→playback-start time from the
  turn's spans (`voice.asr` end → satellite result playback / piper `/speak`
  start, via `make trace-pi` or the journal) and pass it in. The acoustic onset
  arriving later than that (beyond `head_tolerance_ms`) = the head never reached
  the room; the delta is reported as `head_missing_ms_latency`.

- **`--reference-wav <expected.wav>`** → `tts_head_xcorr` (the sharper check).
  Piper is deterministic per voice: render the expected reply text with the same
  voice, and the script slides the *audible* captured response along the
  reference (envelope cross-correlation) to find how far into the reference the
  room audio begins — reported as `head_missing_ms_xcorr` with a match-quality
  score. Immune to ASR hallucination. Render a reference on the Pi with e.g.
  `podman exec radiobox-piper piper --model $PIPER_MODEL_PATH --output_file ref.wav <<< "<expected text>"`
  (or capture the sink monitor of a healthy replay of the same text).
  If quality is below `xcorr_min_quality` the check reports UNRELIABLE instead
  of judging — check the reference text/voice.

## Interpreting the numbers

- `response_latency_ms` — command end → TTS start. The headline "how snappy is it".
- `action_latency_ms` — TTS end → source audio start (routing/buffering time).
- `head_missing_ms_latency` / `head_missing_ms_xcorr` — estimated duration of TTS
  head that never made it into the room. Non-zero ⇒ the first-audio clipping bug.
- `tts_transcript_match` failing while `tts_present` passes usually means the TTS
  **didn't fire** and the source audio got picked up as the "response" — check for
  an implausibly long `response_latency_ms` alongside it.
- `tts_no_dropouts` failing = genuine silence *inside* the TTS ⇒ buffer underrun.
- `tts_no_clipping` failing = peak at/near 0 dBFS ⇒ amplitude clipping (a gain
  stage too hot — unrelated to head-clipping despite the name).
- `tts_loudness` failing = TTS too quiet (check the DAC/mixer path).

## Batch / regression use

To catch regressions, run the script over a folder of captures and diff the
`latency_ms` blocks across runs. The script is pure/deterministic, so it's safe in
CI; gate a build on non-zero exit or on a latency threshold.

## Notes / limits

- Assumes wake+command are spoken contiguously (the RadioBox norm). A mid-phrase
  pause is handled when ASR text is available (wake in region 0, command in
  region 1); without ASR, keep them contiguous.
- Boundary resolution is the VAD hop (~10 ms), so latencies are ±~10–20 ms.
- Tune `vad_margin_db`, `tts_min_dbfs` and the latency ceilings in the spec to your
  room and hardware before trusting pass/fail. The `.weather` / `.play-radio4`
  presets carry measured-realistic ceilings for the RadioBox Pi.
- A phone recording alone proves what the *room* got, not where missing audio was
  lost — pair it with the sink-monitor recorder
  (`pw-record --target kitchen -P stream.capture.sink=true`, see
  `.scratch/tts-first-audio-clipping/`) to split digital vs analog loss.
- For phonetically-robust transcript matching, the fuzzy matcher can be upgraded
  to Double Metaphone via `jellyfish`; the current matcher is digit-word-aware
  difflib + token Jaccard.
