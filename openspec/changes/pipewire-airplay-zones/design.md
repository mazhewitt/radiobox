## Context

Radiobox playback currently runs a bespoke ALSA topology selected by the `xvf_audio_profile` host_var (`tee-16k`/`tee-48k`/`direct-48k`). In prod (`direct-48k`): every producer — mpv, librespot, piper, canned ack, earcon, chime — writes to ALSA `dmix_XVF3800` and out the XVF3800's onboard DAC → 3.5 mm → A10 MkII; the `radiobox-audio-tee` daemon is off; the XVF chip does hardware AEC. In the `tee-*` profiles, the audio-tee daemon fans `plug_tee` out to the Apple USB-C dongle (speaker) and the XVF (AEC reference) via an snd-aloop loopback. Volume "louder/quieter" shells `amixer` on `hw:CARD=Array`/`PCM`. Ducking is the resolver's mpv per-instance volume property (`duckPlayback`/`restorePlayback`); the orchestrator POSTs `/volume/duck`/`/volume/restore` around chimes/TTS.

This change **migrates the whole satellite audio path onto PipeWire + WirePlumber** and adds the living-room Onkyo as a second zone. PipeWire becomes the single mixer/router. The custom `audio-tee` daemon and the `xvf_audio_profile` matrix are decommissioned; the dongle and snd-aloop go with them. Crucially, the XVF3800's hardware AEC references **whatever the chip receives over USB** (`asound.conf:106`, `radiobox-pi.yml:155`: "tracks the USB-IN write level, not the analog output"), so AEC is preserved when PipeWire — rather than dmix — feeds the chip. That fact is what makes full PipeWire safe.

The living-room Onkyo TX-NR6100 (`192.168.2.183`, firmware R107) is **AirPlay-2-only**. The feasibility gate (2026-06-07, see `feasibility/OUTCOMES.md`) proved: PipeWire `module-raop-sink` (legacy RAOP) is **refused — 403 on `ANNOUNCE`**; but **`pyatv`** (AirPlay-2 HAP handshake) streams successfully, with live FIFO audio + volume control confirmed by ear from both the laptop and the Pi. So the living-room sender is `pyatv`, fed by a PipeWire pipe-sink. eISCP (`:60128`) is used to wake the receiver from standby (`PWR01`); once powered the Onkyo auto-selects the AirPlay input.

Everything on the Pi is Podman/Quadlet (no bare host binaries); the Pi mirrors UTM. **mDNS to the Onkyo only works on the shared subnet** — the Pi is on `192.168.2.x` with the Onkyo (so Avahi sees it), but UTM on `192.168.64.x` cannot discover it. So the `living_room` (pyatv) path is validatable on the **Pi** (and on a same-subnet laptop), not on UTM; the `kitchen` zone (XVF DAC) is also Pi-only.

## Goals / Non-Goals

**Goals:**
- One audio engine (PipeWire) for the whole satellite; remove the bespoke audio-tee daemon and the firmware-profile matrix.
- Send content (mpv, librespot) to the living-room Onkyo over AirPlay, selectable by voice, with live re-routing of in-flight playback.
- Keep all voice feedback (TTS, earcon, canned ack, chime) instant and local on the kitchen speaker, always.
- Preserve wakeword detection over music (XVF hardware AEC) under PipeWire.
- Make ducking, volume, and A10 EQ follow the active content zone, kitchen behaving as today.
- Use native Linux audio — no audio engine or AirPlay sender authored in-repo.

**Non-Goals:**
- AEC for the living-room zone (mic far from the Onkyo; accepted).
- eISCP control of the Onkyo (power-off, input naming) — out unless a later need appears.
- More than two zones, multi-room *simultaneous* output, or per-room independent streams.
- Onkyo's native Spotify Connect / DLNA / Chromecast (Pi stays the decoder; Onkyo is a dumb AirPlay sink).
- Re-flashing or changing XVF firmware (we stay on the 48 kHz firmware); the DFU recovery tooling is retained untouched.

## Decisions

### 1. PipeWire owns the satellite audio graph, in its own container; socket shared to all producers
A dedicated `radiobox-pipewire.container` runs `pipewire` + `wireplumber`, owns `hw:CARD=Array` (XVF) exclusively, and publishes its runtime socket dir on a shared named volume. (It does **not** run an AirPlay/RAOP module — see Decision 2: the living-room sink is a local pipe-sink and a separate `pyatv` sidecar does the AirPlay-2 sending.) Every audio producer container — resolver (mpv), librespot, piper, and the satellite process that plays earcon/ack/chime — mounts that volume and connects via `PIPEWIRE_RUNTIME_DIR`/`PULSE_SERVER`. The transport is a Unix socket on a shared volume (not SysV SHM like dmix), so `--ipc=host` is **not** required for it; correct socket-dir ownership/mode is. **Rationale:** PipeWire is designed to own the device and be the mixer — this is the supported, standard configuration (unlike stacking PipeWire on dmix). One engine, one owner, clients decoupled from device wiring.

### 2. Two content sinks; AirPlay via a `pyatv` sidecar reading a pipe-sink (NOT `module-raop-sink`)
**Revised after the feasibility gate (2026-06-07).** The Onkyo TX-NR6100 is **AirPlay-2-only**: it answers RTSP `OPTIONS` 200 but returns **403** to PipeWire `module-raop-sink`'s legacy-RAOP `ANNOUNCE` (verified across RSA/none/auth encryption, udp/tcp, and with NET+AirPlay pre-selected). There is **no PipeWire-native AirPlay-2 sink**, so the Onkyo cannot be a `wpctl`-movable sink node. The proven sender is **`pyatv`** (pure-Python AirPlay-2 client; performs the HAP encrypted handshake the receiver requires) — sound confirmed by ear from both the laptop and the Pi.

- `kitchen` sink = PipeWire ALSA sink on `hw:CARD=Array` (XVF DAC). AEC is preserved: the chip references its own USB-in signal, which PipeWire supplies. (Unchanged.)
- `living_room` sink = a PipeWire **pipe-sink** (`libpipewire-module-pipe-tunnel` / pipe-sink) that writes PCM to a FIFO. A separate **`radiobox-airplay` sidecar container** runs a small `pyatv` service that reads that FIFO and streams it to the Onkyo over AirPlay 2 (`atv.stream.stream_file(fileobj)` — the library API; the `atvremote` CLI cannot take a FIFO). The Onkyo is discovered by **mDNS on the shared subnet** (the Pi is on `192.168.2.x` with the Onkyo, so Avahi sees it — this does **not** work cross-subnet, which is why UTM can't run this path). pyatv 0.17 requires Python ≤3.13.
- **Power/input:** the receiver is woken from standby via **eISCP** (`PWR01` to `:60128`); once powered, **AirPlay auto-selects the Onkyo's input** (no eISCP `SLI` needed). eISCP was a non-goal; this is the "later need" appearing. owntone and Shairport are NOT used (owntone heavier and Python-blocked on trixie; Shairport is a receiver).

**Consequence:** living_room is still reached by **retargeting the content node onto a PipeWire sink** (the pipe-sink) — so the node-retarget model in Decision 5 survives. But because the pipe-sink's PipeWire-side volume does not propagate to the receiver, and the pipe-sink is always locally "present", **living-room volume and reachability go through the pyatv sidecar, not `wpctl`/PipeWire node state** (see Decisions 6 & 7).

### 3. Always-kitchen voice invariant via WirePlumber rules + producer-set properties
Under full PipeWire, voice feedback is a graph client, so the invariant is a routing rule, not structural. Each voice-feedback producer (piper TTS, earcon, canned ack, chime) SHALL set an explicit, recognizable stream property (`media.role=Notification` and/or a dedicated `application.name`/`media.name`), and a WirePlumber rule SHALL pin streams matching those properties to the `kitchen` sink permanently — they never follow the content zone. **Rationale:** this is the standard PipeWire mechanism; the cost over option-C's "by construction" is that the producers must reliably set their properties and the rule must match them — both are explicit tasks, and there is a fail-safe (unmatched → default sink) that must itself default to kitchen-safe behaviour.

### 4. Wakeword capture moves to PipeWire; AEC reference preserved
The wakeword container captures from the XVF via a PipeWire capture node (the XVF capture subdevice). Capture and playback are independent subdevices, so there is no contention with the kitchen sink. The XVF's hardware AEC reference is the chip's USB-in playback signal, which still flows (PipeWire → `hw:CARD=Array`), so echo cancellation is unaffected. **Rationale:** keeps everything on one engine; the standard route. The detection-over-music bar is re-validated in the gate because the path changed, even though the AEC mechanism did not.

### 5. The resolver owns zone state, live re-routing, and reachability
The node-retarget model survives the gate: `living_room` is a PipeWire pipe-sink, so switching zones is still "move the content node onto the target sink." What changes is that for `living_room` the resolver also coordinates the **`pyatv` sidecar** (wake the Onkyo via eISCP, start the AirPlay stream off the pipe-sink's FIFO) and gets reachability/volume from the sidecar rather than from the sink node.

The resolver (playback owner) gains:
- `POST /output/zone {zone}` — moves the active content node(s) onto the target sink via PipeWire metadata/`pw` retarget (no player restart); for `living_room` it also wakes the Onkyo (eISCP `PWR01`) and ensures the `pyatv` sidecar is streaming the pipe-sink FIFO; persists the choice; returns the new zone.
- `GET /output/zone` — current zone.
- Persistence: a JSON file at a fixed path on a dedicated writable named volume (`radiobox-zone-state`, mode 0644, resolver UID); read at startup, default `kitchen` preference when absent.
- **Startup sink discovery:** reconcile the persisted/default preference against sinks actually present; if the preferred sink is absent (e.g. `kitchen` on UTM with no XVF card, or a dead `living_room`), use an available sink as the *effective* zone without overwriting the persisted *preference*.
- The active zone is in-memory single source of truth; zone-switch and duck/volume serialize via the existing `playbackSerial` mutex (closes the zone-switch-during-chime race).
- **Ducking is sink-independent:** it attenuates the player's own mpv `volume` property, which travels with the node across a sink move; `/volume/restore` undoes exactly what a prior `/volume/duck` applied (a `wasDucked` flag captured at duck time), regardless of current zone. The only zone gate is *whether* to duck (kitchen yes, living_room no-op). (librespot lacks an mpv-style volume property — Spotify-content ducking parity in the kitchen is the open Risk, unchanged.)

### 6. Reachability detection — via the `pyatv` sidecar (NOT a PipeWire node state)
The pipe-sink is always locally present, so reachability is about whether **`pyatv` can reach the Onkyo** (mDNS-discovered + RTSP session establishes), surfaced by the sidecar to the resolver (a small sidecar HTTP/IPC endpoint, e.g. `GET /reachable`, plus the result of attempting a stream).
- *Switch-time unreachable:* on `POST /output/zone {living_room}`, the resolver asks the sidecar whether the Onkyo is reachable (mDNS present + a session can be set up) before moving content; not reachable → do not move, leave persisted zone, return a failure the skill speaks.
- *Mid-stream disconnect:* the sidecar reports the AirPlay session dropping (receiver off / off-network); the resolver retargets content back to `kitchen`.
- *Boot with persisted `living_room` while Onkyo off:* startup discovery treats an unreachable Onkyo (sidecar can't see it via mDNS / can't connect) as a dead `living_room` — content does not start there; effective zone falls to `kitchen` without overwriting the preference.

### 7. Zone-aware volume and EQ
`/volume/host` retargets by zone: `kitchen` → `amixer` on `hw:CARD=Array`/`PCM` (today's path, read-back via `amixer sget`); `living_room` → the **`pyatv` sidecar's `atv.audio.set_volume`** (0–100%, AirPlay → the Onkyo's own volume), NOT `wpctl` (the pipe-sink's PipeWire volume doesn't reach the receiver). pyatv volume is already a 0–100 percent scale, so the conversion the RAOP plan needed is gone. Percents are **per-zone-relative**, not perceptually matched across zones (accepted). ⚠️ The Onkyo is a high-power amp — the resolver SHOULD apply a safe maximum cap on the living-room volume. The A10 LinkPlay EQ switching (Dance for music, Spoken Word for Radio 4) is gated on the active zone — applied only when `kitchen`, skipped on `living_room` (already implemented). **Rationale:** "louder" and EQ both affect the speaker the music is actually on; living-room volume rides AirPlay via pyatv, not eISCP.

### 8. Resolver audio-output plumbing learns `pipewire`
The resolver validates `RADIOBOX_AUDIO_OUT` against `{alsa, null}` (`playback.ts` `VALID_AUDIO_OUT`) and branches on `audioOut === 'alsa'` for the mpv `--ao`/`--audio-device` args and the pause/unpause IPC. Setting `ao=pipewire` needs: (a) `pipewire` added to the whitelist; (b) `--ao=pipewire` (no ALSA `--audio-device`); (c) the pause/unpause IPC and other `audioOut === 'alsa'` guards made output-agnostic where they apply to PipeWire. **Rationale:** existing guards would otherwise reject the new output or skip pause/resume — explicit tasks, not trivia.

### 9. Decommission audio-tee and collapse xvf-audio-profile
The `radiobox-audio-tee` daemon/container, the `plug_tee` sink, the snd-aloop loopback, the Apple USB-C dongle fan-out, and the `audio-tee` capability are removed — PipeWire is the mixer. The `xvf_audio_profile` matrix (`tee-16k`/`tee-48k`/`direct-48k`), `audio_tee_enabled`, and the tee/dongle device derivation are removed; the satellite runs a single fixed PipeWire topology on the 48 kHz XVF firmware. The C50 mic rollback aliases are removed (committing to the XVF3800). **Retained untouched:** the XVF DFU recovery-readiness tooling/requirement (it guards firmware flashing, orthogonal to audio routing; prod is already on 48 kHz firmware). **Rationale:** pre-production, cut cleanly — no parallel legacy ALSA path; the end state is materially simpler.

### 10. PipeWire anti-glitch tuning baseline
A PipeWire/WirePlumber config drop-in pins `default.clock.rate=48000`, `allowed-rates=[44100 48000]` (the living-room **pipe-sink runs at 44.1 kHz** to match what pyatv/AirPlay sends, coexisting with the 48 kHz XVF without graph-rate flapping), and a fixed `quantum` (~512 → ~10.6 ms; not latency-critical since the XVF does AEC in hardware). RT scheduling via rtkit requires the PipeWire container to carry `--cap-add=SYS_NICE` and rtprio ulimits (otherwise silently dropped in a container). A udev rule disables USB autosuspend for the XVF. **Rationale:** known PipeWire-on-Pi stability levers; pinning the clock avoids double-resampling on the kitchen path when the 44.1 kHz pipe-sink is active.

## Risks / Trade-offs

- **AirPlay-2-only receiver — RESOLVED by the gate.** Legacy RAOP (`module-raop-sink`) was refused (403); **`pyatv`** (AirPlay-2 HAP) works, proven by ear on the Pi. Residual risk: pyatv's `stream_file(fileobj)` is marked "INCUBATING" and pyatv 0.17 needs Python ≤3.13 — pin the version and isolate it in the sidecar container.
- **Onkyo is a high-power amp.** A wrong/loud volume could damage hearing/equipment. **Mitigation:** the resolver caps the living-room volume at a safe maximum; never send 100%.
- **mDNS is subnet-local.** pyatv discovers the Onkyo only on the shared L2 (the Pi — fine; UTM cannot). **Mitigation:** living-room is a Pi/on-subnet path by design; UTM validates only the resolver/zone logic (mocked), not the live AirPlay.
- **Migration blast radius.** This removes the audio-tee container, snd-aloop, the dongle, and the profile matrix, re-plumbs every producer, AND adds the `radiobox-airplay` (pyatv) sidecar — far more than an additive change. **Mitigation:** the from-scratch deployment gate is mandatory; the Pi proves the pyatv path and the resolver/zone logic; a single clean cut per the pre-production stance.
- **Wakeword detection over music via PipeWire.** The capture path changed (PipeWire node vs raw ALSA), even though the AEC mechanism (chip HW) did not. **Mitigation:** gate re-validates detection-over-music to today's bar before commit; halt-and-investigate if it regresses.
- **Always-kitchen now rule-based, not structural.** A producer that fails to set its stream property could leak voice feedback to the Onkyo (2 s lag). **Mitigation:** producers set explicit properties; WirePlumber rule pins them; the unmatched-stream default must be kitchen-safe; a test asserts an unmatched stream routes to kitchen.
- **PipeWire-in-container fiddliness.** Socket perms/ownership, RT priority (`SYS_NICE`/rtprio), and device access across Podman are finicky. **Mitigation:** model socket sharing on the shared-volume pattern; explicit Quadlet caps/ulimits; smoke test each producer can see and play to both sinks.
- **Live node re-routing across the kitchen sink ↔ living-room pipe-sink.** Different rates (XVF 48 kHz vs pipe-sink 44.1 kHz) — a live retarget could gap or fail to renegotiate; also the pyatv sidecar must (re)attach to the FIFO on switch. **Mitigation:** pinned graph rate + allowed-rates; gate-1.6 tests a live retarget of an already-playing stream (player not killed); the sidecar reopens the FIFO when content arrives; spec accepts a short gap.
- **librespot ducking parity.** Ducking targets mpv's volume property; librespot differs. **Mitigation:** confirm Spotify-content duck in the kitchen and document any gap rather than assume parity.
- **From-scratch deployment gate.** New + removed `.container`, new packages, udev/module/cap changes mean `make test-from-scratch-deployment`, not just `update.yml`.
