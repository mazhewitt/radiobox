## Why

Today all Radiobox playback comes out of one speaker: the XVF3800's onboard DAC → 3.5 mm → A10 MkII in the kitchen, via a bespoke ALSA topology (dmix, the `radiobox-audio-tee` daemon, and a three-value `xvf_audio_profile` matrix). The household has a far better set of speakers driven by an Onkyo TX-NR6100 in the living room, reachable over the network (it answers AirPlay/RTSP on `:7000`).

Rather than bolt living-room output onto the bespoke ALSA stack, we **migrate the satellite's entire audio path onto PipeWire + WirePlumber** — the standard Linux audio engine — and add the Onkyo as a second output zone. PipeWire becomes the single mixer and router: it owns the XVF3800 card, every producer becomes a PipeWire client, the Onkyo is reached via a `pyatv` AirPlay-2 sidecar fed by a PipeWire pipe-sink (the receiver is AirPlay-2-only — legacy RAOP is refused), and zone selection is graph re-routing. This removes the custom audio-tee daemon and the firmware-profile matrix entirely. The end state is *simpler* than today (one engine, no dmix, no tee, no profile var), even though the migration is a real piece of work. Pre-production, so we cut cleanly — no parallel legacy path.

## What Changes

- **Migrate satellite audio to PipeWire + WirePlumber**, running as a containerized `radiobox-pipewire.container`. PipeWire owns `hw:CARD=Array` (the XVF3800) exclusively; every audio producer — mpv (BBC), librespot (Spotify), piper (TTS), the wake earcon, canned ack, timer chime — becomes a PipeWire client over a shared socket. Wakeword capture also moves to PipeWire's capture node.
- **Decommission the `radiobox-audio-tee` daemon and container** and the entire `audio-tee` capability. PipeWire is the mixer now; the snd-aloop loopback and the Apple USB-C dongle fan-out path go with it.
- **Collapse the `xvf-audio-profile` matrix.** The `tee-16k`/`tee-48k`/`direct-48k` selector and `audio_tee_enabled` are removed; the satellite runs a single fixed PipeWire topology on the 48 kHz XVF firmware. (XVF DFU/recovery tooling for the firmware itself is retained, untouched.)
- Define two **content output zones** as PipeWire sinks:
  - `kitchen` — PipeWire owns the XVF3800 DAC → A10. The XVF chip's hardware AEC is preserved (it references its own USB-in signal, regardless of what feeds it).
  - `living_room` — a PipeWire **pipe-sink** (PCM → FIFO) bridged to the Onkyo TX-NR6100 by a **`pyatv` AirPlay-2 sidecar** (`radiobox-airplay` container). No AEC (mic is far from the Onkyo). **Gate outcome (2026-06-07):** the Onkyo is AirPlay-2-only — legacy `module-raop-sink` is refused (403); pyatv (AirPlay-2 HAP) works, sound confirmed on the Pi. The sidecar runs a **command-driven session lifecycle** over eISCP (`:60128`): on start, power on (`PWR01`) → remember the current input → switch to AirPlay → stream the live FIFO; on stop, restore the remembered input → power off (`PWR00`). The resolver drives start/stop from the zone switch (the sidecar stays idle until content is routed there). Live-FIFO playback proven audible end-to-end on the VM (2026-06-09).
- **Voice-selectable active content zone**: content players route to the selected zone sink, moved **live** via PipeWire node retargeting with no player restart. "set/put/move the speaker/audio/music to {living room|kitchen}".
- **Always-kitchen voice invariant**: TTS, earcon, canned ack, and chime always play on the `kitchen` sink, enforced by WirePlumber rules keyed on explicit stream properties (`media.role`/`application.name`) set by each voice-feedback producer. (Under full PipeWire, voice feedback is a graph client, so the invariant is a routing rule, not structural — the rule and the producer-side properties are first-class tasks.)
- **Zone-aware ducking**, decided in the resolver: the orchestrator keeps calling `/volume/duck` blindly; the resolver attenuates only when content is on `kitchen` and no-ops on `living_room`.
- **Zone-aware volume**: "louder/quieter" follows the active content sink — `kitchen` → XVF mixer, `living_room` → the pyatv sidecar's `set_volume` (0–100%, AirPlay → Onkyo). The resolver caps the living-room max (the Onkyo is a powerful amp).
- **Zone-aware EQ**: the A10 LinkPlay EQ switching applies only when the active zone is `kitchen` (the A10 is the live speaker); it is skipped when content is on the Onkyo.
- The active zone is **persisted**; default on first boot is `kitchen`. Startup reconciles the preference against the sinks actually present (so a host with only `living_room`, e.g. UTM, is coherent).
- **PipeWire tuning baseline** (anti-glitch): pinned `default.clock.rate=48000`, `allowed-rates=[44100 48000]`, fixed `quantum`, rtkit/RT scheduling (with the container `SYS_NICE`/rtprio wiring), and a USB-autosuspend-disable udev rule for the XVF.

## Capabilities

### New Capabilities
- `speaker-zones`: selecting which speaker plays content by voice, live re-routing of in-flight playback, the always-kitchen invariant for voice feedback, zone persistence, and receiver-reachability fallback.

### Modified Capabilities
- `playback`: content output is a PipeWire sink selected by zone (was a fixed ALSA device); mpv/librespot use the PipeWire output; host volume retargets to the active zone.
- `audio-duck-on-wake`: ducking becomes conditional on content sharing the `kitchen` speaker with voice feedback.
- `pi-deployment`: adds the `radiobox-pipewire` container; removes the `radiobox-audio-tee` container, the snd-aloop module load, and the Apple USB-C dongle as required hardware; moves the chime/voice-feedback sinks and the USB passthrough onto the PipeWire model.
- `xvf-audio-profile`: the three-value profile matrix, `audio_tee_enabled`, and the tee/dongle device derivation are removed in favour of a single fixed PipeWire topology on 48 kHz firmware. The XVF DFU recovery-readiness requirement is retained unchanged.
- `content-aware-eq`: A10 EQ switching is gated on the active zone (only when `kitchen`).

### Removed Capabilities
- `audio-tee`: the `radiobox-audio-tee` daemon, the `plug_tee` shared sink, the dongle/XVF fan-out, drift correction, AEC-reference timing alignment, and the daemon's deployment scaffolding are decommissioned. PipeWire is the mixer; the XVF supplies its own AEC reference.

## Impact

- **New service**: `radiobox-pipewire.container` (Quadlet) + a shared PipeWire-socket volume + a zone-state volume; **removed service**: `radiobox-audio-tee.container`. Triggers the from-scratch deployment gate (new/removed `.container`, new packages, device access, udev/module changes).
- **Resolver** (`resolver/`): new set-zone endpoint (move active node + persist + expose current zone, with startup sink discovery and pyatv-sidecar reachability detection/fallback); `/volume/duck` and `/volume/host` become zone-aware; the audio-output plumbing learns `pipewire` (`VALID_AUDIO_OUT` + the `audioOut === 'alsa'` mpv-arg/pause-IPC guards in `playback.ts`); mpv + librespot play to PipeWire.
- **Orchestrator** (`crates/radiobox-orchestrator/`): a thin keyword-routed zone-switch skill; the A10 EQ control becomes zone-aware; no change to the blind duck call.
- **Satellite** (`satellite/`, `deploy/`): `asound.conf` dmix/tee/aloop topology removed; voice-feedback producers set PipeWire stream properties; WirePlumber config defines sinks + kitchen-pinning rules; udev/rtkit/clock drop-ins added; dongle udev rule and snd-aloop module load removed.
- **External dependency**: Onkyo TX-NR6100 at `192.168.2.183` as the AirPlay-2 sink, reached by the `radiobox-airplay` (`pyatv`) sidecar, plus eISCP (`:60128`) for wake. Feasibility gate (2026-06-07) proved pyatv works and legacy RAOP is refused; see `feasibility/OUTCOMES.md`. **New service**: `radiobox-airplay` container (also triggers the from-scratch deployment gate).
- **Hardware**: the Apple USB-C dongle is no longer required (already unused in `direct-48k`); the C50 mic rollback path is removed (committing to the XVF3800).
