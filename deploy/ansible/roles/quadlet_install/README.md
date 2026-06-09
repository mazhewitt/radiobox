# quadlet_install role

Deploys systemd-managed Podman containers via Quadlet unit files for the
Radiobox orchestrator, resolver, satellite (wakeword), piper TTS, librespot,
WhatsApp bridge, and — when `pipewire_enabled` — the PipeWire audio engine and
the AirPlay sidecar.

## Audio topology

Audio is owned by a single PipeWire engine (`radiobox-pipewire.service`,
`pipewire-airplay-zones`). PipeWire takes the ReSpeaker XVF3800 card exclusively
and publishes two sinks:

- **`kitchen`** — the XVF onboard DAC → 3.5 mm jack → A10 AUX (hardware AEC
  preserved, since the XVF references its own USB-in).
- **`living_room`** — a pipe-sink whose FIFO the `radiobox-airplay` sidecar
  streams to the Onkyo over AirPlay-2 (eISCP wakes the receiver).

Producers connect through the shared PipeWire/Pulse socket (a Unix socket on a
named volume) rather than ALSA dmix: resolver mpv runs `--ao=pipewire`,
piper/wakeword cues play via `pw-play`, and librespot uses the pulseaudio
backend. There is **no** `--ipc=host` requirement on that path — the transport
is the socket, not SysV SHM.

### Rollback path (`pipewire_enabled: false`)

When PipeWire is disabled, producers fall back to direct ALSA on the XVF: a
shared `dmix_XVF3800` slave (`plug_XVF3800*` aliases in
`satellite/etc/asound.conf`) at 48 kHz, with `--ipc=host` so the dmix SysV-SHM
segment is shared across containers. The device knobs in
`host_vars/radiobox-pi.yml` (`wake_ack_device`, `piper_output_device`,
`wake_chime_device`, `resolver_playback_device`, `librespot_alsa_device`,
`resolver_alsa_device`/`resolver_alsa_mixer_control`) drive this path.

> The legacy audio-tee daemon, its `snd-aloop` loopback, and the Apple USB-C
> dongle fan-out were decommissioned in `pipewire-airplay-zones` §2.6/§2.7. The
> install tasks now only stop + remove any unit/module/udev rule left over from
> a pre-cutover deploy.

## Diagnostics

```bash
# Engine + sidecar health
systemctl is-active radiobox-pipewire.service radiobox-airplay.service

# Confirm the XVF3800 enumerates (Array short-id)
arecord -l | grep Array

# Inspect the PipeWire graph from inside a producer
podman exec radiobox-resolver wpctl status

# Post-deploy probes
make verify-pi
```
