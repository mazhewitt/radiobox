# audio-tee Specification

## Purpose

**DECOMMISSIONED.** The `radiobox-audio-tee` daemon and all associated requirements were removed by the `pipewire-airplay-zones` change. PipeWire + WirePlumber are the satellite's single mixer/router (see capability `speaker-zones`). The bespoke `radiobox-audio-tee` daemon, its `plug_tee` shared sink, the `snd-aloop` loopback, the Apple USB-C dongle fan-out, and all of the daemon's drift/AEC-timing/observability machinery are no longer part of the audio path. The XVF3800 supplies its own hardware AEC reference from its USB-in signal, which PipeWire now feeds directly.

Common migration for the removed requirements: route the producer to the PipeWire `kitchen` sink instead of `plug_tee`/`plug_XVF3800`; the `radiobox-audio-tee` container, the `audio_tee_enabled` host_var, the `snd-aloop` module load, the dongle udev rule, and the `--ipc=host`/dmix scaffolding are removed by this change.

## Requirements

_All requirements removed. See capability `speaker-zones` for the replacement audio routing specification._
