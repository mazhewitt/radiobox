# Cold late-boop is still swallowed after a long idle — first wake of the day is silently abandoned

Status: needs-triage — measurement DONE 2026-10-14 (92 probes, see "## Results 2026-10-14"): idle length is NOT the variable; the A10 alternates between spells where the −42 dBFS poke opens the gate in ~1.3 s and spells where it never opens it, cold or control alike. Fix direction = louder/two-stage poke (decision row 3), needs an audibility check with Maz. Probe timer still running on the Pi (useful for testing poke levels). Step 3 (pw-play stderr) split out as 03, ready-for-agent.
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

## Results 2026-10-14 (Claude, triggered by a real recurrence)

**Recurrence:** 2026-10-14 07:51:58 CEST, turn `65b09cec-5960-4c92-b167-b7e317fc206f`.
First wake after ~13.7 h idle. Poke started, `late_boop_gated wait_ms=1438`, user
heard no boop but spoke anyway ("play radio 4", dispatched after the boop window),
`orch.tts.confirm` fired at 07:52:08, Radio 4 (tier3, 6.4 s resolve) started ~07:52:15.
User heard **the radio but no boop and no TTS confirm**. The A10 was on-network the
whole time (ping OK, `getPlayerStatus` OK, EQ applied over https at 07:52:15). Only
one wake detection since 05:00; no verifier rejections.

**Probe summary** (`/var/lib/a10-gate-probe/results.ndjson`, 10-01 17:35 → 10-14 04:25):

| kind | probes | gate opened | first_play_ms when opened (min / median / max) |
|---|---|---|---|
| cold (≥3 h idle, up to 5.9 h) | 47 | 25 (53 %) | 1039 / 1333 / 2108 |
| control (5 min later) | 45 | 26 (58 %) | 1065 / 1363 / 2589 |

`pwplay_rc` = 0 and stderr empty on all 92 → the poke always plays (row 4 ruled out).
Default sink = `kitchen` (poke not misrouted).

**The variable is not idle length; it is an A10 state that lasts hours to days.**
When it opens, it opens in ~1.3 s even after 6 h idle (the July model holds). When the
A10 is in a "deaf" spell, the cold probe AND its 5-min control both stay `stop` for
the full 15 s. Deaf spells (CEST): 10-04 05:35→17:40, 10-07 17:35→10-09 11:40 (~42 h),
10-10 22:25→10-11 10:30, 10-12 05:25→11:20, 10-13 13:05→10-14 04:25 (and
today's 07:51 wake). A few isolated misses in between (10-02 17:35, 10-02 23:35,
10-03 05:40/11:35, 10-13 01:05).

The spells do NOT correlate with the A10 EQ preset (Voice "Spoken Word" vs Music
"Dance"; checked every `eq:` line since 10-01). Playback sessions sometimes end a
spell (10-04 19:04, 10-09 13:16, 10-12 12:01) and sometimes come just before one starts
(10-10 08:49, 10-13 08:11), so it looks like an internal A10 state, not something we set.
Loud content (radio, normal-level TTS) still opens the gate in a deaf spell, so this is a
**signal-sense threshold** that moves, not a dead input stage (unlike 09-28).

**Why the earlier 14-day "≥3 h idle → 9/9 missed" stat looked like idle:** the first
wake of the day falls outside the 139 s gate-hold window of any earlier activity, so
it is the only turn that depends on the poke alone; later turns ride a gate opened by
earlier content.

**Decision:** row 3 of the table applies, generalised. A −42 dBFS poke opens the gate
only ~55 % of the time, regardless of idle. Next step is to test the July −36 / −30 dBFS
candidates **during a deaf spell** (the probe can be pointed at an alternative
asset), then check audibility with Maz. A gate-confirmed boop (row 2: poll
`getPlayerStatus`, boop on `play`) would not help on its own, because in a deaf spell
the gate never opens until real content plays.
