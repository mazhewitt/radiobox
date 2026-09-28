# A10 silent on line-in while every telemetry point says "sound" — fixed by power-cycling the A10 (+ Pi reboot)

Status: needs-triage (filed 2026-09-28 — one occurrence; open question is whether a probe can catch "amp electrically gated open but no room audio", and whether the Pi reboot was needed at all or only the A10 power cycle)
Reported: 2026-09-28
Reporter: Maz (by ear) + Claude (read-only Pi/A10 checks)
Severity: high when it happens (total silence: no ack, no TTS, no radio), rare

## What happened

Post-deploy verification 2026-09-28. Two wakes at 13:47:38 and 13:47:56
("play world service", both detected at 0.97 / 0.80, transcripts correct). The
whole chain reported success and Maz heard NOTHING in the kitchen — no
`aye_alright` ack, no spoken confirmation, no radio. Maz then power-cycled the
A10, rebooted the Pi, and the next turns (play World Service, stop, weather)
were audible and correct (~15:55).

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
for the record, (2) power-cycle the A10, (3) say "hey jarvis, what's the weather"
(needs TTS, no resolver), (4) only if still silent reboot the Pi.
