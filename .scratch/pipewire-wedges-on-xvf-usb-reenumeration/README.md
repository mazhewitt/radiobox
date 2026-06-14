# PipeWire wedges into an infinite spin-loop after the XVF3800 re-enumerates → total audio loss, no spoken answers

Status: resolved (2026-06-14) — promoted to OpenSpec change `pipewire-single-owner-xvf` (archived `openspec/changes/archive/2026-06-14-pipewire-single-owner-xvf/`). Durable Ansible mask shipped to the Pi in `xvf3800_init` + a `verification` single-owner check; deployed and verified green across a reboot. Defence-in-depth udev self-heal (D4) split to `.scratch/xvf-udev-self-heal-producer-resync/`.
Reported: 2026-06-14
Reporter: mazda

## RESOLUTION 2026-06-14 — real root cause was a SECOND PipeWire (host vs container)

The spin-loop below was only the surface symptom. The deeper, recurring root
cause: **two PipeWire daemons both try to own the XVF sound card.**

- `radiobox-pipewire` *container* = the intended exclusive owner (kitchen +
  living_room sinks). Rootful, system.slice.
- The **host login-session PipeWire** (`pipewire`/`wireplumber`/`pipewire-pulse`
  under `mazhewitt`'s `systemctl --user`, UID 1000) — auto-started by an
  **autologin console session** (`seat0`/`tty1`, alive since the Jun 11 cutover).
  It enumerates the XVF as a generic "Analog Stereo" card and grabs it.

The USB PCM is exclusive-open per direction, so whichever daemon wins the race
holds the hardware. On the morning's `-71` re-enumeration (and again on EVERY
reboot) the **host** session grabbed the XVF first; the container then either
spin-looped on `front:2c/2p: No such device` OR its kitchen-sink node existed but
could never open the ALSA device — so every client (`piper /speak`, `pw-play
--target kitchen`) **hung forever** waiting for a device that never opens. The
graph looked perfect (`audio_out:pipewire success`) while nothing reached the
speaker. Stopping the host services was NOT enough — socket-activation kept
reviving them.

Compounding hardware issue the same day: the **A10 speaker had also crashed**
(LinkPlay API reachable but `status:play` + silent; then dropped fully offline).
A physical wall power-cycle recovered it (confirmed by its startup chime).

### Fix applied live on the Pi (durable across reboot, but NOT in the repo)

```
systemctl --user stop  pipewire.socket pipewire-pulse.socket pipewire.service pipewire-pulse.service wireplumber.service
systemctl --user mask  pipewire.socket pipewire-pulse.socket pipewire.service pipewire-pulse.service wireplumber.service
sudo systemctl restart radiobox-pipewire           # container acquires the now-free XVF, 0 errors
sudo systemctl restart radiobox-piper radiobox-librespot radiobox-airplay radiobox-wakeword radiobox-resolver radiobox-orchestrator
```
Verified: container `pw-play --target kitchen` → XVF PCM `state: RUNNING`,
`hw_ptr` advancing; `piper /speak` returns in 4s (was hanging 18s); audible TTS
on the kitchen A10. Mask persists via `~/.config/systemd/user/*->/dev/null`.

### TODO — make it durable in the repo (this is why status stays open)

1. **`xvf3800_init` role (or new `pi_audio_host` role):** on Pi targets, mask the
   host-session PipeWire (`pipewire`/`pipewire-pulse`/`wireplumber` + their
   sockets) for the service user, OR disable the autologin console session that
   spawns it (`seat0`/`tty1`). The container must be the *sole* XVF owner. Without
   this, a from-scratch re-provision re-introduces the bug.
2. Keep the udev-restart / watchdog ideas below as defence-in-depth for the
   re-enumeration trigger, but #1 is the actual fix.
3. Note the A10's instability (offline-on-reboot) separately — possibly flaky
   power/network to the speaker.

---
## (original report — surface symptom)


## Problem

When the ReSpeaker XVF3800 (USB `2886:001a`, ALSA card `Array`) re-enumerates
on the USB bus **once**, the `radiobox-pipewire` engine — which owns the card
exclusively — does **not** recover. It keeps the stale PCM handle open and spins
in an infinite ALSA recovery loop:

```
spa.alsa  alsa-pcm.c: alsa_recover()  front:2c: snd_pcm_status error: No such device
spa.alsa  alsa-pcm.c: alsa_recover()  front:2p: ... No such device
```

…at roughly **600 errors/second**, indefinitely. The card itself comes back
healthy and present (`/proc/asound/cards`, `lsusb`, `aplay -l` all show it) — the
only broken thing is the wedged PipeWire engine. While wedged, **no audio can
play**: TTS, earcons, mpv streams, librespot, AirPlay all silently fail.

User-visible symptom: **the Pi stops giving spoken answers.** The full voice
pipeline still works — wakeword fires, ASR transcribes, intent + programme
selection succeed (all `ok=true`) — but the reply never plays and the turn dies:

```
orch.tts.confirm  ... ok=false   (≈5 s)
orch.recv         ... ok=false   after the 30 s turn timeout
```

So from the kitchen it looks like "I asked it something and got silence."

## Observed 2026-06-14

- Single XVF re-enumeration burst (dmesg: `usb 1-1: USB disconnect` → new device
  number, with error `-71`/EPROTO; `usbhid ... probe failed -71`). Only 3
  disconnect events total — **not** continuous flapping.
- That one burst was enough to wedge PipeWire permanently (~46k accumulated
  `No such device` errors before intervention).
- Manual recovery confirmed working:
  `sudo systemctl restart radiobox-pipewire.service`, then restart the producers
  (`radiobox-piper radiobox-librespot radiobox-airplay radiobox-wakeword`).
  Post-restart: 0 errors, `POST 127.0.0.1:8091/speak` → `success:true,
  audio_out:pipewire` audible on the kitchen speaker.

## Why this matters

This is an unattended household device. A single transient USB glitch on the mic
silently takes voice output offline until someone notices and does a rootful
`systemctl restart` over SSH. There is no self-healing today — nothing watches
for the wedged state, and PipeWire never breaks out of the recovery loop on its
own.

## Fix directions (for the next agent)

1. **udev-triggered restart** — on XVF `2886:001a` add/remove (or `bind`/`unbind`),
   fire a decoupled `systemd-run --no-block systemctl restart
   radiobox-pipewire.service` (+ a `Wants=`/`PartOf=` so the audio producers
   restart with it). Mirrors the delayed-`systemd-run` pattern already settled on
   in [[xvf3800-pcm-resets-on-usb-enum]] for the same enumeration trigger —
   consider landing both off one udev rule.
2. **Watchdog on the spin-loop** — detect sustained `front:2*: No such device`
   (or a healthcheck that probes a 0-byte play to the kitchen sink) and restart
   the engine. Fits the broader
   [[service-healthcheck-auto-restart-all-containers]] /
   [[self-healing-unattended-operation]] direction.
3. **Upstream angle** — check whether a PipeWire `api.alsa` node property
   (e.g. device reservation / `node.suspend-on-idle`, or
   `api.alsa.disable-batch` / re-open-on-error behaviour) lets the engine drop
   and re-acquire the card on `-ENODEV` instead of spinning. Cheapest fix if it
   exists.

## Open questions

- Does restarting `radiobox-pipewire` alone suffice, or must the producers always
  be cycled with it? (On 2026-06-14 I restarted both; unverified whether the
  producers auto-reconnect to a fresh socket on their own.)
- Is the `-71`/EPROTO re-enumeration itself preventable (cable, power, Pi 5 USB
  port, the still-attached Apple USB-C dongle on the same bus), or do we just
  have to recover gracefully from it? Treat graceful recovery as the priority.

## Repro / diagnosis notes

- Stack is **rootful** podman: `podman ps` as `mazhewitt` is EMPTY — use
  `sudo podman ps` / `sudo systemctl list-units '*radiobox*'`.
- Beware `journalctl --since "N minutes ago" | grep -c`: it counts the dead
  pre-restart PID's storm too. Filter by the live `MainPID` or use a tight
  `--since "30 seconds ago"` window to confirm the new engine is actually clean.
