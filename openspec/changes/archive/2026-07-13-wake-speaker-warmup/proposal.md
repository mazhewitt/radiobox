# Wake speaker warmup

## Why

The first ~1.4 s of spoken output is lost in the kitchen after sustained playback silence: the A10's line-in input stage is signal-sensing-gated and takes ~1–2 s of continuous analog signal to open (hard-step unmute, not disabled by the app's "sleep: never" setting). Root-caused 2026-07-10 with a sink-monitor + phone recording of a real clipped turn — the digital output was complete and on time while the room got only the tail ("…four") — and confirmed via the A10 HTTP API flipping `status: stop → play` ~1 s after signal onset (`.scratch/tts-first-audio-clipping/`). Every reply after idle greets the user with silence where its first words should be.

## What Changes

- On wake detection, when no audio is already playing, the satellite starts a quiet warm-up keep-alive signal into the kitchen sink so the A10's input gate is open before the spoken reply arrives (wake → reply is ~1.8–2.5 s; the gate opens ~1–2 s after signal onset — the poke wins the race for free).
- Non-wake spoken output (WhatsApp-initiated TTS, timer chimes, any orchestrator-triggered speech with no preceding wake) gets an equivalent warm-up lead-in before the audible content, since it has no wake moment to exploit (the 2026-07-08 22:33 confirmed clip was a WhatsApp→piper turn).
- The warm-up signal is unobtrusive in the room (low-level shaped noise or a ~40 Hz tone — not 10–15 Hz infrasonics, which high-pass filtering may strip before the A10's detector sees them) and long enough to trip the detector (the existing 60 ms tick cue is proven insufficient).
- Warm-up is skipped when the chain is already warm (audio currently playing, or recent playback within the A10's measured re-arm window).

## Capabilities

### New Capabilities

- `speaker-warmup`: spoken output reaches the room from its first phoneme after any idle period — the system warms the amplifier's signal-sensing input gate ahead of speech, and the warm-up itself is not disruptive.

### Modified Capabilities

<!-- none — audio-duck-on-wake, spoken-response, and wake-word-loop requirements are unchanged; warm-up is additive behavior alongside them -->

## Impact

- `satellite/src/wakeword.py` — play warm-up via `pw-play` on the existing PipeWire socket at wake detection (same pattern as tick/boop cues); new asset or generated signal under `sounds/`; `pyproject.toml` `py-modules` if a new module is added.
- Orchestrator (`crates/radiobox-orchestrator`) — warm-up lead-in on the non-wake spoken paths (piper `/speak` dispatch, canned playback for WhatsApp/timer turns), or delegation of that lead-in to the satellite/piper container.
- No changes to PipeWire topology, XVF configuration, or the A10 EQ integration.
- Open measurement feeding the design: the A10 re-arm time (idle duration before the gate closes again) — watcher `a10-mode-watch` is logging transitions on the Pi to `~/a10-mode-watch.txt`; its result sets the "recently played" skip window.
