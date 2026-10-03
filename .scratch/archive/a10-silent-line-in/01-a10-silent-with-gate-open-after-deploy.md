# 2026-09-28 post-deploy silence = TWO faults: (1) A10 line-in stage dead while every telemetry point said "sound" — fixed by power-cycling the A10; (2) 20 min later the XVF3800 dropped off USB 5× in 80 s → ~3 min wake outage (known re-enumeration class, self-heal fired)

Status: closed (2026-10-03, Maz) — accept-and-record: the fix for fault 1 is power-cycling the A10 (see Recipe). No tripwire or API hunt. If it recurs often, consider a scheduled weekly A10 reboot. Fault 2 is tracked in `xvf-udev-self-heal-producer-resync`. — was: needs-triage (filed 2026-09-28, timeline corrected 16:30 — fault 1 (A10) is a hardware/amp question: accept-and-record the recipe, or hunt an API field that reflects the analog input stage; fault 2 (XVF3800 USB re-enumeration storm) is the `xvf-udev-self-heal-producer-resync` class — D4 fired as designed, evidence + the two remaining gaps recorded there; nothing here is a deploy regression)
Reported: 2026-09-28
Reporter: Maz (by ear) + Claude (read-only Pi/A10 checks)
Severity: high when it happens (total silence: no ack, no TTS, no radio), rare

## What happened (Maz's corrected timeline, 2026-09-28)

Post-deploy verification. Two wakes at 13:47:38 and 13:47:56 ("play world
service", detected at 0.97 / 0.80, transcripts correct). The whole chain
reported success and Maz heard NOTHING in the kitchen — no `aye_alright` ack,
no spoken confirmation, no radio. World Service kept playing (silently) to the
A10 for two hours.

1. **~15:44 Maz power-cycled the A10 and waited → World Service became
   audible.** The Pi side had been fine all along. **A10 power cycle alone
   fixed fault 1.**
2. **15:45:10 "Hey Jarvis, stop" — wake detected (0.77) but the command was not
   captured**: VAD saw no speech behind loud World Service, orchestrator got
   `hey, jarvis.` only → `wake.stripped_empty` → boop + re-prompt window →
   `wake.no_speech_after_boop`. (Barge-in stop during loud playback — separate
   class, noted, not investigated here.)
3. **15:45:41–15:46:59 the XVF3800 dropped off USB and re-enumerated 5 times**
   (kernel: device numbers 11→12 (failed, `error -71`)→13→14→15→16). Fault 2
   begins — see the section below.
4. 15:47:52 Maz stopped playback from the WhatsApp control group → worked
   (orchestrator/resolver alive; `/stop` ok in 503 ms).
5. 15:48–15:49 "Hey Jarvis" weather / World Service: nothing. The wakeword
   container was in its second hang-until-health-kill cycle until 15:48:16 and
   was listening again from ~15:48:39 (residual readings resumed), but by then
   Maz had given up.
6. 15:49:55 Maz rebooted the Pi (up 15:50:48). Play / stop / weather fine.

## Fault 2 — XVF3800 USB re-enumeration storm (15:45:41–15:48:39)

| Time | Event | Source |
|---|---|---|
| 15:45:41 | `usb 1-1: USB disconnect, device number 11`; re-enumerates as 12, HID probe fails `-71`, disconnects again, re-enumerates as 13 | kernel `-b -1` |
| 15:45:41 | PipeWire `front:2c/2p … No such device` spin begins (15 322 lines to 15:47:10) | radiobox-pipewire |
| 15:45:42 | `Stopping radiobox-pipewire.service` — the udev `86-…-replug.rules` → `radiobox-pipewire-replug.service` (D4) fired on the `add`; SIGTERM ignored, SIGKILL at +10 s, restarted 15:45:52, card back as sink id 50 at 15:45:58 | systemd |
| 15:45:54 | wakeword `no capture frames within 1.5s; reopening capture stream` → PortAudio `HandleXrun/AlsaRestart/snd_pcm_prepare` **spin, 537 444 + 1 301 866 journal lines suppressed**, `/health` 503 → `HealthOnFailure=kill` at 15:46:45 (status 137), restart 15:46:50 | radiobox-wakeword |
| 15:46:05, 15:46:08, 15:46:54 | three more disconnect/re-enumerate pairs (→14, →15, →16); replug restarts PipeWire again 15:46:06 and 15:47:00 (each a 10 s SIGKILL stop), final engine up 15:47:15 | kernel / systemd |
| 15:47:11 | wakeword (fresh container, opened against the dying engine) `no capture frames` again → same spin (1 847 184 lines suppressed) → killed 15:48:11, restarted 15:48:16 | radiobox-wakeword |
| ~15:48:39 | `aec.residual` readings resume → wake capture live again | radiobox-wakeword |

Total wake outage ≈ 3 min; kitchen playback was already stopped via WhatsApp
so its silence during the storm was moot. **No deploy regression**: the same
sequence ran on 2026-09-25 03:38 (2 disconnects, replug fired, wakeword hang →
kill → back at 03:39:53, 85 s outage) with nobody in the room.

Natural re-enumerations in the last 30 days (kernel `usb 1-1: USB disconnect`,
all boots): 09-05 18:30 (×2), 09-06 21:33, 09-13 13:06–07 (×4), 09-25 03:38
(×2), 09-28 15:45–46 (×5). Every one is followed by a wakeword status=137 kill
within ~90 s. The other 137 kills in the window (09-12, 09-13 10:45/17:01,
09-14, 09-19, 09-20, 09-23, 09-27 18:48, 09-28 10:48) coincide with deploys
(PipeWire restarted under the satellite) — expected.

Today's storm came ~1–2 min after the A10 power cycle. The XVF3800's line-out
feeds the A10's line-in, so an electrical transient is plausible — but 09-25
03:38 had no A10 event, so it is not the only trigger. `vcgencmd get_throttled`
= 0x0; the array is USB-2 bus-powered (`bMaxPower` 400 mA) on `1-1` directly.

## What the telemetry said while the room was silent (13:47–14:05)

| Point | Reading | Verdict |
|---|---|---|
| satellite | wake detected, capture ok, `ack.fired_deferred` at +2.8 s, dispatch 200 | fine |
| orchestrator | ASR ok, intent ok, `orch.tts.confirm` ok (2.6 s), `orch.resolve` `/play` ok | fine |
| resolver | `resolver.mpv.first_playing` ok after 4.2 s; mpv `pause=false mute=false volume=100 ao-volume=100`, `time-pos` advancing, `audio-device=pipewire/kitchen` | fine |
| PipeWire (container) | single daemon; `kitchen` = ALSA sink `front:2` (XVF3800) state `running`, mpv stream linked; `pw-record --target kitchen -P stream.capture.sink=true` = **−24.6 dBFS** | signal leaves PipeWire |
| XVF3800 ALSA | `PCM` 70 % / −18 dB / unmuted (the designed baseline, set at engine start) | fine |
| A10 HTTP API | `getPlayerStatus`: `mode 60` (line-in) `status play` `vol 100` `mute 0` | "gate open", yet silent |
| kitchen mic | `aec.residual` −73 dB → −39 dB the moment playback started; `pw-record --target kitchen_mic` = −18 dBFS | **misleading** — see memory `a10-tts-clipping-investigation` (inverted room truth) |
| pipewire log | producer clients connected at exactly the ack/TTS times (`detected old client version 4` = piper's pw-play) | feedback reached the engine |

No WARN/ERROR in orchestrator/resolver/wakeword logs, kernel log empty, no USB
re-enumeration, `/health` green, `a10.reachable=true`.

Things checked and ruled out as deploy regressions: PipeWire restarts on every
deploy (yesterday too); `set XVF PCM to 70%` is 2026-07-12 code and equals
`xvf3800_init_pcm_baseline` 42/60; the wpctl sink volume 0.50 is not set by any
of our code (WirePlumber default, same every restart); group_vars move (D1) did
not touch any audio key; `wakeword.env` rendered byte-identical.

## Open questions

**Fault 2 (XVF3800) — recorded in `.scratch/xvf-udev-self-heal-producer-resync/README.md` (2026-09-28 comment); summary:**
- Hardware: why does the array drop off USB roughly weekly? Cable/port/power question for Maz (try a different port or a powered hub; the 400 mA bus-powered draw on a Pi 5 is within spec but the `-71` protocol errors during re-enumeration smell electrical).
- Satellite: on device loss the `break` out of `sd.InputStream` never returns — PortAudio spins in xrun recovery, flooding the journal (0.5–1.8 M lines per episode) until the health check kills the container ~50 s later. A fast path (abort the stream / detect ENODEV / bound the close) would cut each episode by ~40 s and stop the flood. Two such cycles today because the fresh container opened against an engine that was itself being replug-restarted.
- Engine: every replug restart costs the 10 s SIGTERM→SIGKILL because the pipewire container does not exit on SIGTERM.

**Fault 1 (A10):**

1. Was the Pi reboot needed? Everything on the Pi looked correct; the A10 power
   cycle alone would be the parsimonious fix. Next time: power-cycle the A10
   FIRST and re-test before touching the Pi.
2. The A10 reports `status play` even when nothing is playing (seen 16:0x with
   playback stopped) — so `getPlayerStatus` is NOT usable as a "room is getting
   audio" signal. Is there any A10 API field that reflects the actual line-in
   stage? (`getStatusEx` shows nothing obvious.)
3. Related history: A10 off-network 2026-09-12 (memory `a10-tts-clipping-investigation`),
   line-in signal-sense gate 2026-07. This looks like a third A10 failure mode:
   input stage dead while the network side is healthy.
4. Only detectable by ear today. A cheap tripwire would be a spoken "is the
   kitchen audible?" check after deploy — or accept and just record the recipe.

## Recipe (until triaged)

Room silent + all green: (1) `curl -sk https://192.168.2.182/httpapi.asp?command=getPlayerStatus`
for the record, (2) power-cycle the A10, (3) **wait 3 minutes before judging the
wake path** — if the XVF3800 re-enumerates (`journalctl -k | grep "usb 1-1"`),
the self-heal needs up to ~3 min and the wakeword unit will show status=137
kills meanwhile, (4) say "hey jarvis, what's the weather" (needs TTS, no
resolver), (5) only if still silent after that, reboot the Pi. A Pi reboot was
NOT needed today; it just short-cut the last minute of self-heal.

## Comments

**2026-10-03 — closed (Maz).** Fault 1 is accepted as a known A10 failure
mode. The fix is to power-cycle the A10, using the Recipe above: A10 first,
wait 3 min, and reboot the Pi only if the room is still silent. No detection
work (open question 4) and no hunt for an API field that reflects the line-in
stage (open question 2). If this starts happening often, the next step is a
scheduled weekly A10 reboot. Reopen with the dates of recurrences if so. Fault 2
(XVF3800 re-enumeration) stays open in `xvf-udev-self-heal-producer-resync/`.
