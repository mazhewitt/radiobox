# `make test-utm` Probe ZW6 fails: fixture-mode wake bails on `vad_no_speech`

Status: resolved
Reported: 2026-05-13
Resolved: 2026-05-14 (verified end-to-end on UTM)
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

## Resolution (2026-05-14)

Diagnosed offline by running silero VAD over the original fixture WAV:

```
0–928ms   : "Hey Jarvis"              (continuous speech)
960–1520ms: ~600ms silence gap        ← exceeds vad_no_speech_ms=500
1568–2528ms: "play radio 4"            (continuous speech)
2528ms+   : trailing silence
```

Wake fires near ~900–1000 ms. The next frames `vad_endpointed_capture`
consumes are the 600 ms silence gap. With `vad_no_speech_ms=500` and
no speech yet seen, the live VAD bails at 512 ms — before the
"play radio 4" portion ever reaches it. Confirmed root cause #2 from
the suspect list (vad-no-speech-ms too tight relative to fixture
inter-phrase gap).

**Fix: trim the silence gap in
[sounds/wake-play-radio4.wav](../../sounds/wake-play-radio4.wav).**
The recording has an unnaturally long 600 ms pause between "Hey
Jarvis" and "play radio 4"; real users don't pause that long. Cut
500 ms out of the middle of the gap and re-saved. New profile:

```
0–928ms   : "Hey Jarvis"
928–1088ms: 160ms silence              ← well under vad_no_speech_ms=500
1088–2048ms: "play radio 4"
2048ms+   : trailing silence
total     : 2148 ms (was 2648 ms)
```

Two earlier-considered fixes were rejected:

- **fixture-mode-specific `vad_no_speech_ms` default** (initially
  attempted) — adds a config branch that makes fixture-mode probes
  test a different VAD threshold than production. Worse: a real
  regression on the tight 500 ms threshold could pass the fixture
  probe.
- **bump the global default to 750–1000 ms** — slows late-boop
  response in alsa mode, which was deliberately tightened
  (500 → 1000 → 500) for snappy "go ahead" cueing.

Trimming the artifact keeps the fixture honest: the recording now
represents realistic user-spoken pacing and exercises the same
production VAD config the live alsa path uses.

Test-comment touch-up in
[satellite/tests/test_wakeword_vad.py](../../satellite/tests/test_wakeword_vad.py)
updates the "~3 s" / "2.5 s gate" wording to match the new 2.1 s
duration. The functional gate (`captured_ms < 2300`) is still
generous.

### Verification (2026-05-14 UTM smoke)

Deployed to UTM and re-ran the wake-loop. The original failure
symptom is gone:

```
wake.capture: vad_endpointed=true, vad_speech_ms=1056,
              vad_no_speech_bailed=false
```

(vs the original failure's `vad_speech_ms=0,
vad_no_speech_bailed=true`.)

Probe ZW6 itself still fails on a **different** downstream issue:
the orchestrator's `/listen` round-trip takes 28.5 s because the
laptop-side ASR server (`192.168.64.1:8645`) wasn't running, so the
pipeline falls back to gemma audio-mode (slow cold-start). The
satellite's `/listen` POST times out at 30 s.

That layer-3 failure is filed as
[[asr-fast-path-missing-on-utm-makes-zw6-time-out]] — the VAD fix
here is complete and verified.

## Related fixes

This sits in the same family as `scoped-dispatch-prose-refusal-on-audio`
and `mcp-contract-tests-stale-vs-orchestrator-tts` — small drift in
production VAD/dispatch tunables that broke test fixtures or
test-asserted invariants without breaking live UX.
