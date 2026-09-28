# XVF re-enumeration self-heal needs producer re-sync before it can ship (split from pipewire-single-owner-xvf D4)

Status: ready-for-human (2026-09-28 — D4 is firing on NATURAL re-enumerations now (5 episodes in 30 days, see the 2026-09-28 comment); the two open gaps are the satellite's hang-until-health-kill on device loss and the engine's 10 s SIGKILL stop — decide whether to spend on either) — was: ready-for-human (2026-07-12) — **D4 SHIPPED** after the failure recurred live (three XVF re-enumerations in 90 s at 12:50–12:52 CEST 2026-07-12; engine spin-looped on stale handles, kitchen silent while wake capture kept working). Implemented per this issue's plan: `roles/xvf3800_init` now installs `86-radiobox-xvf3800-replug.rules` (udev `RUN+=` on XVF sound-card `add`) → oneshot `radiobox-pipewire-replug.service` that restarts `radiobox-pipewire.service` only when it is already active (boot cold-plug is a no-op). Engine restart alone, per the 2026-07-08 producer measurements. Validated by new `verify.sh` Probe XVF2 (synthetic `udevadm trigger --action=add` → engine restarted and settled active; green on radiobox-pi 2026-07-12). PHYSICAL-REPLUG VALIDATED 2026-07-12 ~15:43 CEST: real unplug/replug fired the udev rule, the oneshot restarted the engine (settled active within ~12 s), WirePlumber re-acquired the card (kitchen sink + kitchen_mic present), and playback resumed — a brief post-replug silence was the A10 line-in signal-sense gate reopening, not a stack failure. Remaining before closing: the engine-healthcheck strengthening only — `pw-cli info 0` still can't see a dead ALSA node, so a wedge from a cause *other than* re-enumeration stays undetected.
Reported: 2026-06-14
Reporter: agent (split from OpenSpec change `pipewire-single-owner-xvf`, task 3.4)

## Why this is split out

`pipewire-single-owner-xvf` shipped the **primary** fix: mask the host login-session
PipeWire so the `radiobox-pipewire` container is the sole, uncontested owner of the
XVF card (groups 1–2 + 4). That eliminates the recurring failure mode (two daemons
racing for the exclusive-open card after reboot / re-enumeration).

The change's **D4** (defence-in-depth) proposed a udev rule keyed on `2886:001a add`
that fires `systemd-run --no-block systemctl restart radiobox-pipewire.service` so the
engine cleanly re-acquires the card if it ever wedges on a re-enumeration *without*
host contention. It is deferred here because of an **unresolved open question (task
3.1)**:

> Does restarting `radiobox-pipewire` alone recover, or do the producers
> (piper / mpv / librespot / wakeword) also need to restart?

Live evidence (design.md Context, 2026-06-14) is that **producers held stale engine
connections and hung after an engine restart**. Shipping a udev rule that restarts the
engine but leaves producers wedged could be *net-negative* — it would convert a
re-enumeration into a guaranteed producer wedge. So the rule must not land until the
producer-resync behaviour is measured and made reliable.

## What needs doing (the deferred D4 work)

1. **Measure on the live Pi (resolves 3.1):** with the stack healthy, run
   `sudo systemctl restart radiobox-pipewire.service`, then immediately
   `curl -s -XPOST piper /speak` (and an mpv play). Does it return in ~4s or hang ~18s+?
   Record the result.
2. If producers hang: give the producer Quadlets a `PartOf=radiobox-pipewire.service`
   (or `BindsTo=`) so systemd cascades the restart, rather than enumerating each unit in
   the udev `RUN`. Re-measure. (Note: editing producer `.container` Quadlets pulls this
   into `make test-from-scratch-deployment` scope.)
3. Once engine+producer restart recovers reliably, extend
   `roles/xvf3800_init`'s `85-radiobox-xvf3800.rules` with the `ACTION=="add"` rule
   (keep the existing autosuspend rule intact) + the `udevadm control --reload` / trigger
   handler. (Was tasks 3.2 / 3.3.)
4. Validate by physically replugging the XVF (or USB de-auth/re-auth) and confirming
   kitchen audio recovers with no manual intervention.

## Notes

- The `container-self-healing` healthcheck path already partially covers wedged
  producers, which lowers the urgency of D4.
- Parent change spec scenario "Kitchen audio recovers after the XVF re-enumerates"
  (speaker-zones) remains only *partially* satisfied until this lands — masking removes
  the contention cause, but a contention-free re-enumeration wedge is not yet auto-healed.
- 2026-07-18 (housekeeping sweep): no NATURAL re-enumeration since the
  2026-07-12 storm. Loki shows the replug + pcm-restore oneshots firing only
  during deploy-time verify probes (2026-07-13 06:06, 2026-07-14 18:03), both
  completing cleanly (`Finished … pcm-restore` ~12 s after trigger). D4 is
  holding; the remaining engine-healthcheck strengthening (detect a wedge from
  a cause other than re-enumeration) is still the only open item.

- 2026-09-28 (Claude, read-only forensics after Maz's post-deploy test; full
  timeline in `.scratch/a10-silent-line-in/01`): **natural re-enumerations are
  back and roughly weekly** — kernel `usb 1-1: USB disconnect` on 09-05 18:30
  (×2), 09-06 21:33, 09-13 13:06–07 (×4), 09-25 03:38 (×2), 09-28 15:45–46
  (×5, one enumeration failing with `error -71`). **D4 works**: each `add`
  fired `radiobox-pipewire-replug.service` and the engine came back with the
  card (09-25 03:38:32 → 03:38:43; 09-28 three restarts, last up 15:47:15).
  What still costs time, per episode:
  1. **Satellite hang-until-health-kill.** `capture.py` logs `no capture
     frames within 1.5s; reopening capture stream` and `break`s out of the
     `sd.InputStream` context, but the close never returns — PortAudio spins
     in `PaAlsaStream_HandleXrun → AlsaRestart → snd_pcm_prepare` on the
     vanished device at ~30 k lines/s (journald suppressed 0.5–1.8 M lines
     per cycle), `/health` goes 503, `HealthOnFailure=kill` fires ~50 s
     later, systemd restarts the container 5 s after that. On 09-28 this ran
     TWICE (the fresh container opened against an engine that was itself
     mid-replug), so wake capture was dead 15:45:54 → ~15:48:39 (~3 min); on
     09-25 once, 03:38:44 → 03:39:53 (85 s). A bounded close (abort the
     stream on ENODEV / a watchdog around `InputStream.__exit__`) would cut
     ~40 s per cycle and end the journal flood.
  2. **Engine stop = 10 s SIGKILL every time** (`StopSignal SIGTERM failed to
     stop container radiobox-pipewire in 10 seconds`) — the entrypoint's
     `wait -n` does not forward SIGTERM to pipewire/wireplumber.
  3. Hardware: 09-28's storm started ~1–2 min after Maz power-cycled the A10
     that the XVF line-out feeds, but 09-25 03:38 had no A10 event. The array
     is bus-powered (400 mA) directly on `1-1`, `get_throttled` 0x0. Worth a
     cable/port swap before any software work.
  Neither gap is a regression; both are the "producer re-sync" this issue was
  opened for. The `.scratch/a10-silent-line-in/01` file carries the recipe
  ("wait 3 min before judging the wake path").
