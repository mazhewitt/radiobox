## REMOVED Requirements

The entire `audio-tee` capability is decommissioned. PipeWire + WirePlumber become the satellite's single mixer/router (see capability `speaker-zones`), so the bespoke `radiobox-audio-tee` daemon, its `plug_tee` shared sink, the snd-aloop loopback, the Apple USB-C dongle fan-out, and all of the daemon's drift/AEC-timing/observability machinery are no longer part of the audio path. The XVF3800 supplies its own hardware AEC reference from its USB-in signal, which PipeWire now feeds directly.

Common migration for every requirement below: route the producer to the PipeWire `kitchen` sink instead of `plug_tee`/`plug_XVF3800`; the `radiobox-audio-tee` container, the `audio_tee_enabled` host_var, the `snd-aloop` module load, the dongle udev rule, and the `--ipc=host`/dmix scaffolding are removed by this change.

### Requirement: Shared playback sink for the satellite audio stack

**Reason:** PipeWire is the shared mixer now; producers connect to the PipeWire socket and play to the `kitchen` sink rather than a shared ALSA `plug_tee` PCM.
**Migration:** Producers set `PIPEWIRE_RUNTIME_DIR`/`PULSE_SERVER` and play via PipeWire; `plug_tee` is removed from `asound.conf`.

### Requirement: Fan-out to dongle and XVF3800 with mono downmix and per-branch rate conversion

**Reason:** There is no two-output fan-out; PipeWire drives the XVF DAC directly and the XVF does its own AEC from its USB-in signal. The dongle is removed.
**Migration:** None needed — single output to the XVF via PipeWire; AEC reference is the chip's own USB-in.

### Requirement: Mono downmix preserves AEC reference correctness

**Reason:** The daemon-side downmix existed to feed the chip a correct far-end reference over a separate USB write. With PipeWire feeding the XVF directly, the chip references what it actually plays.
**Migration:** None — handled by the XVF chip; PipeWire stereo→device handling applies normally.

### Requirement: Per-output failure isolation

**Reason:** Specific to the two-output daemon. PipeWire manages sink lifecycle; living-room (RAOP) failure handling is specified in `speaker-zones`.
**Migration:** Living-room reachability/fallback is covered by `speaker-zones`; the kitchen sink is a local device managed by PipeWire.

### Requirement: Per-output adaptive drift correction

**Reason:** The daemon's two-clock drift controller is obsolete; PipeWire handles clocking/resampling, with a pinned graph rate.
**Migration:** None — PipeWire clock/quantum config (see `pi-deployment`) replaces it.

### Requirement: AEC reference timing alignment via configurable per-output delay

**Reason:** The per-output delay buffer aligned a separately-written AEC reference. The XVF now references its own output directly.
**Migration:** None — chip-internal alignment.

### Requirement: Stable dongle ALSA card identity via udev

**Reason:** The Apple USB-C dongle is removed from the audio path (already unused in `direct-48k`).
**Migration:** The `85-radiobox-dongle.rules` udev rule and `hw:CARD=Dongle` references are removed.

### Requirement: All plug_tee writer containers share the host IPC namespace

**Reason:** dmix/SysV-SHM sharing is gone; PipeWire's transport is a Unix socket on a shared volume, which needs no shared IPC namespace.
**Migration:** Remove `--ipc=host` where it was only for dmix; mount the PipeWire socket volume instead.

### Requirement: Audio-tee daemon ordered before plug_tee writers

**Reason:** No daemon to order against. Producers depend on the PipeWire service instead.
**Migration:** Producer units order `After=` the `radiobox-pipewire` service.

### Requirement: Structured observability for daemon health

**Reason:** The daemon is removed; PipeWire/WirePlumber provide their own logging and `wpctl` introspection.
**Migration:** Use `wpctl status`/PipeWire logs for audio-graph observability.

### Requirement: Single-path rollback preserved

**Reason:** The tee was an additive layer over a single-path ALSA stack; with the full PipeWire migration there is no tee layer to roll back from, and (pre-production) rollback is git-revert + from-scratch redeploy, not an in-place ALSA fallback.
**Migration:** Revert the change and redeploy the prior commit to restore the legacy ALSA stack.
