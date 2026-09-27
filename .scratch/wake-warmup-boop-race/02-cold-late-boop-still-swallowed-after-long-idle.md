# Cold late-boop is still swallowed after a long idle — first wake of the day is silently abandoned

Status: needs-info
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
