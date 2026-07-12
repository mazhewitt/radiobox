# XVF re-enumeration self-heal needs producer re-sync before it can ship (split from pipewire-single-owner-xvf D4)

Status: ready-for-agent (2026-07-08) — the blocking live-Pi measurement happened during a real incident; see [02-incident-2026-07-08-and-producer-measurements.md](02-incident-2026-07-08-and-producer-measurements.md). Engine restart alone suffices (piper reconnects per-request, wakeword self-heals via its health 503). Ship D4 + strengthen the engine healthcheck (it missed this wedge).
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
