## Why

Voice control today supports only relative volume (`louder` / `quieter`, hardcoded ±10%). Hitting a target loudness takes multiple commands and is bound to your starting point — uncomfortable for the kitchen rig where you often want to jump straight to "background" or "loud enough to hear from the hallway". A spoken 0-10 scale (`set volume 7`) is the natural Echo-style interface and maps cleanly onto small-integer ASR, which Whisper renders reliably.

This lands in Phase 3 (on-VM containers) without touching deployment or routing — it extends the existing host-mixer path that both BBC and Spotify already share.

## What Changes

- **Voice surface**: `set volume <N>`, `volume <N>`, `set the volume to <N>` where `N ∈ 0..=10` (digit or word form) → new `PlaybackAction::VolumeSet(u8)` claimed via regex on the fast path.
- **Orchestrator dispatch**: `playback_control` accepts `action: "volume_set"` with `level: 0..=10`, maps linearly to host percent (`level × 10`), forwards to the resolver's host-mixer endpoint. Out-of-range levels return a graceful refusal envelope.
- **Resolver endpoint**: `POST /volume/host` extended to accept `{ "absolute_percent": 0..=100 }` as an alternative body to the existing `{ "delta_percent" }`. Maps to `amixer sset Master <N>%` (native absolute form).
- **Silent on success** — matches the existing `volume_up` / `volume_down` rule. The audible change is the confirmation; no Piper TTS, no canned ack.
- **Provider-agnostic** — like the existing volume path, no `current_provider` branching.

Out of scope (deliberate, follow-up if needed): `mute`, `full volume` / `max` aliases, relative-by-N (`louder by 2`), spoken confirmation when idle, per-source perceptual loudness recalibration.

## Capabilities

### New Capabilities

(none — this extends an existing capability)

### Modified Capabilities

- `playback`: Adds the `volume_set` action to `playback_control` and extends `POST /volume/host` to accept an absolute body shape. The existing `volume_up` / `volume_down` / `delta_percent` behaviour is untouched.

## Impact

- **Affected code**:
  - `crates/radiobox-voice/src/types.rs` — new `PlaybackAction::VolumeSet(u8)` variant (first payload-bearing variant in the enum).
  - `crates/radiobox-voice/src/tools.rs` — regex matcher for `(set (the )?)?volume( to)? <N|word>` covering 0-10 digit and word forms; level extracted into the action.
  - `crates/radiobox-voice/src/eval.rs` — action name mapping (`volume_set`).
  - `crates/radiobox-orchestrator/src/skills/playback_control/volume.rs` — dispatch branch for `VolumeSet` (level → percent, range validation, refusal envelope on out-of-range).
  - `crates/radiobox-orchestrator/src/playback_ops/volume.rs` — new `volume_set(state, percent)` entry point (parallel to the existing relative `volume`).
  - `crates/radiobox-orchestrator/src/resolve/host_volume.rs` — variant call carrying `absolute_percent`.
  - `resolver/src/hostVolume.ts` — accept `absolutePercent` branch, shell `amixer sset Master <N>%`.
  - `resolver/src/playRoute.ts` (or wherever `/volume/host` is wired) — accept the new body shape.
- **APIs**: Backwards-compatible extension of `POST /volume/host`. Existing `{ delta_percent }` callers unaffected.
- **Hardware/deployment**: None. Same host ALSA `Master` mixer, same kitchen Pi + ReSpeaker XVF3800 → A10 MkII W rig.
- **Dependencies**: None new. `amixer` already shipped on the Pi.
- **Risk**: Linear `N × 10` mapping may feel top-heavy because amixer's `%` is dB-linear in practice — recurving is a follow-up if the family finds midrange unusable.
