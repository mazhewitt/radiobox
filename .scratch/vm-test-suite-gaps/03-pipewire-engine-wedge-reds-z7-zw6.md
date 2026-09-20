# Dev-VM PipeWire engine stops draining playback after hours up — Z7 and ZW6 go red for an environment reason

Status: needs-info — one occurrence; reproduce or catch the next one with the engine's logs BEFORE restarting (they were empty of anything but `flatpak check failed` noise this time). If it recurs, the fix candidates are (a) a `verify.sh` pre-probe that runs `timeout 5 pw-play <silent wav>` from the piper container and names "engine stall" instead of letting Z7/ZW6 fail as code, and/or (b) a healthcheck on `radiobox-pipewire` that exercises a sink, not just the socket.
Reported: 2026-09-20
Reporter: Claude (scratch-loop batch gate)

## What happened

`make test-all` on radiobox-vm failed Z7 (Piper `/speak` → 500
`playback_timeout`: "pw-play playback did not finish within 5.6s") and ZW6
(fixture wakeword round-trip never reached resolver `playing`). Everything else
passed. `radiobox-pipewire` had been Up 11 h (healthy); piper/resolver/wakeword
had just been recreated by `make deploy-vm`.

Proof it was the engine, not the new images: inside the piper container a
0.5 s **silent** WAV also stalled (`timeout 10 pw-play /tmp/t.wav` → exit 124);
`pw-cli ls Node` showed `kitchen`/`living_room` sinks present; the engine log
had only `mod.access flatpak check failed` + `detected old client version 4`
warnings. `systemctl restart radiobox-pipewire` (then piper/resolver/wakeword)
→ `/speak` 200 in 0.84 s. No code changed in between.

## Why it matters

The batch that was being gated (resolver span fixes, zone-state mount, an
orchestrator test, lockfiles) had nothing to do with audio; a red Z7 reads as
"Piper broke" and costs a diagnosis each time. The archived
`vm-piper-speak-hang` bounded the child so this surfaces as a typed 500 instead
of a hang — good — but the probe still cannot say *engine stall*.

## Not yet known

- Whether the wedge is time-based (11 h), triggered by client churn (many
  container recreations attach/detach streams), or the Fusion HD-Audio device
  underneath stalling. The `detected old client version 4` lines are from
  pw-play/mpv in trixie vs the engine — noted, probably unrelated.

## Comments
