# Cold late-boop is still swallowed after a long idle — first wake of the day is silently abandoned

Status: needs-info — measurement RUNNING since 2026-10-01 10:05 CEST (transient `a10-gate-probe.timer` on the Pi, see "## Refinement 2026-10-01"); decide the fix from the decision table once ≥3 cold samples are in. Step 3 (pw-play stderr) split out as 03, ready-for-agent.
Priority: medium
Reported: 2026-09-27
Reporter: mazda (prod — "radiobox unresponsive for a short while this morning, maybe the A10 was sleeping")

Reopens `.scratch/archive/wake-warmup-boop-race/01-cold-boop-swallowed-first-wake-after-idle.md`,
which was closed 2026-09-13 WITHOUT the by-ear cold-gate check and said
"if a first-wake-after-idle is swallowed again, reopen with the turn_id".

## Symptom

First wake after ~12 h idle (2026-09-27 09:24 CEST, turn `2952566b-3aca-4043-bb3e-828d6281bcb4`):
user says "Hey Jarvis", waits for the boop, hears nothing, says "Hey Jarvis"
again ~5 s later (that repeat became the *command* → `wake.stripped_empty`
→ orchestrator reprompt boop → still nothing heard → `wake.no_speech_after_boop`
at 09:24:29). Retry at 09:24:38 with the command in one breath ("play world
service") worked normally; A10 EQ applied over https at 09:24:46, so the amp
was on the network the whole time. No service restarted, no errors, Pi up 20 d.

## Evidence (Pi journal, CEST)

```
09:24:13.937 wake detected confidence=0.970
09:24:13.938 warmup.started asset=warmup.wav            <- cold turn, poke runs full 8 s
09:24:14.484 wake.no_speech no_speech_ms=500
09:24:14.484 wake.late_boop_gated wait_ms=1453           <- boop fires ~2.0 s after poke start
09:24:22.505 wake.boop_then_listen_dispatch speech_ms=960   (gap after boop: 5206 ms)
09:24:23.591 orch: wake.stripped_empty raw_transcript="hey, jarvis."
09:24:23.592 orch: wake.reprompt (orchestrator plays boop #2, ~9.7 s after poke start)
09:24:29.726 wake.no_speech_after_boop — returning to listening
09:24:38.332 wake detected confidence=0.780  -> "stay jarvis, play world service" -> OK
```

## 14-day population (journal 2026-09-13 → 09-27, every `wake.late_boop_gated`)

`idle_before` = time since the previous wake detection. HEARD = a command was
dispatched after the boop; MISSED = `wake.no_speech_after_boop` (may include
false wakes with nobody present, but never for the long-idle rows below —
those are the user's first attempt of the morning/afternoon).

| idle before wake | late boops | heard | missed |
|---|---|---|---|
| ≥ 3 h | 9 | 0 | 9 |
| < 2 h | 25 | 11 | 14 |

Long-idle rows: 09-14 11:42 (3.1 h), 09-15 12:24 (4.1 h), 09-16 18:21 (9.5 h),
09-17 12:26 (5.1 h), 09-18 08:08 (12.1 h), 09-19 03:16 (6.9 h, false wake)
and 12:03 (8.8 h), 09-26 11:16 (12.9 h), 09-27 09:24 (11.9 h). Every one missed.

Gate wait is always ~1.45 s (lead-in 2000 ms clamp), i.e. the model assumes
the gate opens ≤2 s after signal start — measured 1.18 s in July against a
gate that had been closed for minutes, never against one idle for hours.
Today even the reprompt boop at +9.7 s was not heard, so after a long idle
the A10 line-in stage takes far longer than 2 s to pass audio (deeper
standby), or the −42 dBFS poke no longer trips signal-sense from that state.

Cold turns where the user says the command in the same breath as the wake
phrase do NOT need the boop and succeed (the reply lands 4–6 s later); only
the "say the wake word, wait for the cue" pattern dies.

## What is NOT the cause

- Not a Pi/service hang: all units continuous, `/health` 200 throughout.
- Not the A10 off-network (2026-09-12 mode): EQ apply succeeded 30 s later.
- Not the PipeWire sink suspending: `kitchen` is `node.always-process=true`,
  `session.suspend-timeout-seconds=0`, state running.
- Poke start is logged on every wake; `warmup.py` pipes pw-play stderr and
  never logs it, so a silently failing poke is still unobservable (known).

## Next (needs a measurement, not a code change yet)

1. Time the gate after a real long idle: `systemd-run --on-calendar` on the
   Pi at ~05:30 to `pw-play` the warm-up while polling
   `https://192.168.2.182/httpapi.asp?command=getPlayerStatus` at 100 ms and
   log the stop→play flip latency; optionally a phone/room recording of a
   boop at +2 s, +5 s, +10 s. Compare with the 1.18 s July figure.
2. Depending on the number: raise `WARMUP_MAX_LEAD_IN_MS` for long-idle
   turns (needs the 64-frame capture-queue coupling noted in issue 01 fixed
   first), or replay the boop once the gate is confirmed open, or have the
   satellite skip the wait entirely and let the orchestrator reprompt.
3. Log pw-play stderr from `start_warmup` so a failed poke is visible.

## Refinement 2026-10-01 (Maz + Claude)

### Measurement installed (step 1)

`probe/a10_gate_probe.py` (in this directory) was copied to the Pi as
`/home/mazhewitt/a10_gate_probe.py` and runs as root every 5 min from a
**transient** timer:

```
sudo systemd-run --unit=a10-gate-probe --on-calendar='*:0/5' \
  --timer-property=AccuracySec=1s /usr/bin/python3 /home/mazhewitt/a10_gate_probe.py
```

Each tick polls the A10 once. Any `status != stop` stamps `last_active`.
When the box has been idle for **≥ 3 h** (no A10 activity and no `wake detected`)
and no probe has run in the last 6 h, it plays **the exact poke a wake plays**
(`podman exec radiobox-wakeword pw-play --media-role=Notification
/opt/radiobox/canned/warmup.wav`, −42 dBFS, inaudible). Meanwhile it polls
`getPlayerStatus` (~100 ms + RTT) for 15 s. Five minutes later it runs a
**control** probe: the gate has been closed only minutes, which is July's 1.18 s
condition. Each probe writes one JSON line to `/var/lib/a10-gate-probe/results.ndjson`
with `idle_s`, `first_play_ms` (null = never opened within 15 s), pw-play rc and
stderr, and the raw samples.

Read results: `ssh radiobox-pi 'sudo cat /var/lib/a10-gate-probe/results.ndjson' | jq -c '{kind,idle_s,first_play_ms,pwplay_rc}'`.
Stop it: `sudo systemctl stop a10-gate-probe.timer` (a reboot also removes it).
Caveats: the idle clock started at install (10:10), so the earliest cold probe is
~13:10. Idle granularity is 5 min. A probe also pre-warms the gate for any
real wake within the next ~139 s, which is harmless.

### Decision table (fill in from the results)

| Cold result (≥3 h idle) | Means | Fix |
|---|---|---|
| `first_play_ms` ≤ ~2000, same as control | Gate model holds; the late boop is lost somewhere else | Not the gate. Record a sink-monitor + room mic of a real cold turn (July's v8 method, see memory `a10-tts-clipping-investigation`) to see whether the boop is emitted at all |
| 2000 < `first_play_ms` ≤ 8000 | Deeper standby, gate opens more slowly | **Gate-confirmed boop**: satellite polls `getPlayerStatus` after a cold wake and boops ~0.6 s after `play` (status→room lag measured in July), capped at 8 s, falling back to today's fixed lead-in if the A10 API is unreachable (09-12 off-network mode). Needs the 64-frame (~5 s) capture-queue coupling from issue 01 fixed first |
| `null` (never opens in 15 s) while control opens | −42 dBFS can't trip the sensor from deep standby | Louder or two-stage poke. Next experiment is the July −36/−30 dBFS candidates on a cold slot; check audibility with Maz before shipping |
| `pwplay_rc != 0` or stderr non-empty | The poke itself fails after idle | Fix pw-play/PipeWire (that's what 03's logging would show in prod) |

Control probes should land near 1.18 s. If they don't, the probe is wrong;
fix it before trusting the cold numbers.

### Split out

- `03-log-warmup-pwplay-stderr.md`: step 3, ready-for-agent.
