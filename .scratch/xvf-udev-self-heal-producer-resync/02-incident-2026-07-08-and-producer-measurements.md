# Incident 2026-07-08: XVF re-enumeration wedged the engine for 3.5h; producer-resync measured live

This incident hit the exact failure mode this issue predicts, and the recovery
resolved the open question (task 3.1) that blocked D4. The udev self-heal rule
is now unblocked — see measurements below.

## Timeline (all times CEST)

- **~18:50** — user power-cycled the AudioPro A10 amp (diagnosing a separate
  wake-clipping symptom; the A10's LinkPlay network module had crashed).
- **18:52:10** — the XVF3800 **re-enumerated on USB** (dmesg: new device
  instance `0003:2886:001A.0004`; boot-time instance was `.0001`). Only an
  analog 3.5mm connection exists between A10 and XVF — suspected electrical
  transient through the shared audio ground, or coincidence with a spontaneous
  XVF chip reboot (documented in `../archive/xvf3800-pcm-resets-on-usb-enum/`).
- **19:24:07 → 22:0x** — `radiobox-pipewire` spun on a stale PCM handle:
  continuous `spa.alsa front:2c: snd_pcm_status error: No such device` /
  `do_prepare()` / `alsa_recover()` error spew, thousands per second at times.
- **Symptom:** kitchen sink node reported state `running` (`pw-cli info`), but
  `pw-top` showed QUANT 0 / RATE 0 — **not ticking**. New clients (`pw-play`,
  `pw-record`) connected and hung forever; a scheduled acoustic probe at 21:57
  produced no audio and wrote a 44-byte (header-only) capture. `kitchen_mic`
  had ERR ≈ 789k; the wakeword's `alsa_capture` client ERR ≈ 316M.
- **The pipewire container healthcheck (`pw-cli info 0`) passed the whole
  time** — the daemon was alive, only the ALSA node was dead. Container
  self-healing therefore never fired. This is a detection gap (see below).
- **22:2x** — manual `systemctl restart radiobox-pipewire.service` recovered
  the engine (~11s).

## Producer-resync measurements (resolves task 3.1)

After the engine restart, per producer:

| Producer | Recovered? | How / how long |
|---|---|---|
| piper | **yes, on its own** | `POST /speak` returned HTTP 200 in **2.3s**, audio audible; no restart needed |
| wakeword | **yes, via its own healthcheck** | audio loop stalled on the stale connection (`audio_loop_alive:false`, health 503) → container self-healing restarted the unit ~**75s** later; loop ticking again |
| mpv / librespot | not measured (nothing was playing) | — |

Conclusion: **restarting `radiobox-pipewire` alone is sufficient** for the
voice path — piper reconnects per-request, and the wakeword's existing
health-503-on-stall + self-healing covers its stale connection (bounded ~1-2
min wake outage). No `PartOf=`/`BindsTo=` cascade appears necessary for those
two. mpv mid-stream behaviour remains unmeasured; acceptable to ship D4 and
observe.

## What to ship (unblocked D4 + one new detection gap)

1. **The udev rule (original D4):** extend `roles/xvf3800_init`'s
   `85-radiobox-xvf3800.rules` with an `ACTION=="add"` rule on `2886:001a`
   firing `systemd-run --no-block systemctl restart radiobox-pipewire.service`
   (keep the autosuspend rule). This turns a re-enumeration wedge into a ~1-2
   min self-healed outage.
2. **Engine wedge detection (new):** the Quadlet healthcheck `pw-cli info 0`
   cannot see this failure. Strengthen it to assert the kitchen sink is
   actually scheduling (e.g. `pw-top -b -n 1` shows `kitchen` with RATE > 0
   when clients exist, or grep the last N journal seconds for the
   `snd_pcm_status error: No such device` spew). Belt to the udev rule's
   braces: catches wedges with no enumeration event.
3. Remember the **PCM baseline interplay**: an engine restart re-applies
   `set_xvf_pcm_level` (100 → clamped 60), clobbering the user's chosen
   volume (was 42/60 before this incident). Fine for self-heal frequency, but
   worth noting in the user-facing behaviour.

## Related

- Original wake-clipping investigation (first TTS phonemes lost after long
  idle) is still open — overnight acoustic probe scheduled 2026-07-09 06:30.
  Tonight's wedge is a *distinct* failure mode from the (suspected) A10
  signal-sense standby, but overlaps in symptom space ("radiobox silent").
- `../archive/xvf3800-pcm-resets-on-usb-enum/` — the same re-enumeration also resets
  the PCM mixer level; its delayed/retried udev apply could piggyback on the
  same rule file.
