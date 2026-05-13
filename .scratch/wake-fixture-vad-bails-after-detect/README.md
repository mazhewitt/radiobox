# `make test-utm` Probe ZW6 fails: fixture-mode wake bails on `vad_no_speech`

Status: needs-triage
Reported: 2026-05-13
Reporter: mazda (surfaced while UTM-smoke-testing the per-skill-prompt-toolset-ownership change)

## What

`make test-utm` Probe ZW6 ("fixture-mode wakeword round-trip") fails on a clean deploy. Journalctl on the UTM VM shows the wakeword container DOES detect the wake phrase at confidence 0.753 — but then immediately bails:

```
INFO radiobox.wakeword wake detected model=hey_jarvis confidence=0.753 capturing 4000 ms
INFO radiobox.wakeword wake.capture_open t_since_detect_ms=0 preroll_bytes=25600
{"schema": "radiobox.span/v1", "stage": "wake.capture", "dur_ms": 1, "attrs": {"vad_endpointed": false, "vad_speech_ms": 0, "vad_no_speech_bailed": true}}
INFO radiobox.wakeword wake.no_speech model=hey_jarvis confidence=0.753 no_speech_ms=500
INFO radiobox.wakeword input stream ended
```

So: wakeword detected `hey_jarvis` ✓, opened capture ✓, but the VAD `no_speech_ms=500` timeout fired before the command portion of the WAV registered any speech — `vad_speech_ms=0`. Then `input stream ended` because the fixture WAV is short.

The fixture in question is [`deploy/satellite/fixtures/wake-play-radio4.wav`](../../deploy/satellite/fixtures/wake-play-radio4.wav) — a recorded "hey jarvis, play radio 4" utterance.

## Why this matters

- **Definition-of-done blocker for any voice-touching change.** `make test-utm` is the gate; one red probe blocks it.
- **The actual wake → intent path still works.** Confirmed by curling `/say` directly: "play radio four" → `play_live_radio`, "set a five minute timer" → `start_timer`, "what's the weather" → `weather_query`. So this is fixture-shape vs production-VAD-config drift, not a real wake regression.

## Suspected root cause

Either:
1. The bundled fixture WAV's command-section RMS / SNR is below the new VAD speech threshold, so the VAD never registers speech in the 500ms `vad_no_speech_ms` window. The fixture was recorded when the VAD had different thresholds.
2. The VAD's `vad_no_speech_ms=500` is too tight for the gap between wake-phrase end and command-phrase start in this fixture.

Either way, the fix is satellite-side: re-record the fixture against today's VAD config, OR loosen `vad_no_speech_ms` to ~750-1000 for fixture mode.

## Adjacent context

This is NOT caused by the per-skill-prompt-toolset-ownership (S2.5) change — S2.5 only touches orchestrator-side prompt/toolset assembly. The wakeword container is satellite-side. UTM smoke confirmed via direct `/say` calls that the orchestrator's intent path (incl. the new LLM aggregator) handles the three representative utterances correctly.

Likely overlaps with:
- [`.scratch/wake-late-fire-instrument-gap/`](../wake-late-fire-instrument-gap/) — wake detection timing
- [`.scratch/canned-ack-overlaps-confirmation/`](../canned-ack-overlaps-confirmation/) — separate timing issue

Promote to an OpenSpec change if the fix needs more than a one-line VAD parameter tweak or a fixture re-record.
