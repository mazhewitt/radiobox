## Why

Today the wake-detect flow branches awkwardly: in `alsa` mode we pause/duck, **then** play the boop, **then** open capture. The boop fires unconditionally as an immediate "I heard you" cue. This makes one-shot phrasing like "hey jarvis play radio 4" impossible from idle (the boop interrupts the user's own command), and it forces the satellite to commit to an audible response before knowing whether the user actually wants to say anything. We want a single policy across all states (idle, music playing, alarm/chime playing) and the affordance to say everything in one breath when no acknowledgement is needed.

This is a Phase 3 (on-VM containers / Pi+UTM Quadlet) change; it touches the satellite (Pi) wake loop and the orchestrator's duck mediation. Tiers 1/2/3 content all sit downstream of this flow and are unaffected at the resolution layer.

## What Changes

- **BREAKING**: Remove the unconditional pre-capture boop. The boop becomes a **late cue** that only fires when VAD bails on no-speech within the listening window.
- Wake detection SHALL **always** trigger a duck/pause cycle, regardless of idle vs playing — there is no longer an idle short-circuit. (`/listening/start` already returns `paused:false` for idle, so this collapses cleanly.)
- **BREAKING**: Wake detection during a firing alarm/timer chime SHALL now duck the chime (volume-attenuate it by ~20 dB, mirroring the existing timer-fires-during-radio duck), where today the chime is left at full volume. Without this, the user's barge-in command is drowned out by the chime. The orchestrator's chime context override (so "stop" during a chime silences the chime, not the radio) is preserved.
- Capture SHALL open **immediately** after the duck acknowledgement (or after the `/listening/start` timeout), not after a boop. This is what lets "hey jarvis play radio 4" be captured in one shot.
- The boop's role shifts from "I'm listening" to "still listening, did you mean to summon me?" — it is informational, not promissory.
- The capture audio buffer SHALL retain audio from **before the wake-word phrase started**, so the dispatched WAV includes the wake phrase itself plus all command audio. The orchestrator strips the wake phrase from the ASR transcript before LLM invocation. This is more robust than trying to slice "just the command" — OpenWakeWord fires anywhere from mid-trigger to ~150 ms after the phrase ends, making the exact boundary hard to pin.
- The no-speech bail threshold (`RADIOBOX_WAKE_VAD_NO_SPEECH_MS`) drops from 1500 ms to 1000 ms, since this same threshold now gates the late-boop ("still listening?" feedback) and 1500 ms feels too long for that role.
- No change to the post-capture canned ack (`right_you_are`, etc.) — that already only plays when `speech_seen=true`, which is the correct trigger.

## Capabilities

### New Capabilities
<!-- none — this change reshapes existing wake/duck behaviour -->

### Modified Capabilities
- `wake-word-loop`: boop is no longer played pre-capture; capture opens immediately after `/listening/start` resolves; a late-boop SHALL fire on no-speech bail-out before returning to listening state; pre-capture ring buffer retains audio from wake detection through capture open.
- `audio-duck-on-wake`: the earcon requirement moves out of this capability into `wake-word-loop` (cues live with the wake loop); the "wake-word detection does not duck a firing chime" rule is replaced with a chime-attenuation rule so barge-in is audible over an alarm; pause/no-pause semantics generalise to a single "always POST `/listening/start`, orchestrator decides duck strategy" path.
- `speech-understanding`: ADDED a wake-phrase strip requirement — the orchestrator strips "hey jarvis" (and common mis-transcriptions) from the ASR transcript before LLM invocation, applied only to `source=wakeword` requests.

## Impact

**Affected services**
- `satellite/` (Python wake loop, Pi) — capture timing, ring buffer, late-boop trigger
- `crates/orchestrator/` — no contract change to `/listening/start` or `/listen`; duck mediation already handles idle correctly
- Canned manifest / `sounds/canned/` — late-boop asset decision (reuse `boop.wav` or new asset)

**Affected tests / fixtures**
- `wake-word-loop` fixture scenarios that assert "boop plays before capture" become "boop plays after no-speech bail"
- Live `alsa`-mode E2E in DESIGN test plan needs an update for one-shot capture
- Manual UTM validation runbook for "hey jarvis stop"

**Open questions captured in design.md**
1. Ring-buffer depth (how many ms of pre-capture audio to retain so the leading consonant of a barged-in utterance isn't clipped)
2. VAD silence threshold for late-boop trigger (current `RADIOBOX_WAKE_VAD_NO_SPEECH_MS=1500` is the no-speech bail — does the late-boop fire at the same threshold, or earlier?)
3. AEC reference stream must include the **ducked** music level (not the pre-duck level) so ASR isn't polluted; XVF3800 hardware AEC reference routing to confirm
4. Late-boop asset: reuse `sounds/canned/boop.wav` (audible signature change in meaning) or commission a distinct "still-listening" cue
