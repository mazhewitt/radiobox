# Cold late-boop is still swallowed after a long idle — first wake of the day is silently abandoned

Status: ready-for-human (measured 2026-11-10; decision owed — see Comments). Remaining for the human: stop and disable a10-gate-probe.timer, remove the Pi probe scripts (/home/mazhewitt/a10_gate_probe.py, the a10_trial script, /var/lib/a10-gate-probe), optionally listen to the 10-24 clip, and archive 02 + 03 — was: ready-for-agent (after 2026-10-25): FIXED. Deployed to the Pi 2026-10-18 and prod-confirmed by ear 10-19 (the probe shows the poke opening the gate 0/4 times and API resume 4/4). Remaining: once the prod week is out, re-check the first wake of each day plus the probe's resume arm. Then stop `a10-gate-probe.timer`, remove the Pi scripts, and archive 02 + 03. Plan item 3 split to `04`. — was: ready-for-agent: fix found 2026-10-18. `setPlayerCmd:resume` on the A10 opened the gate silently 3/3 times during a deaf spell (Maz confirmed by ear). Implement the "Revised fix plan" (satellite nudge at wake, mode-60 + stop guard; then chime and orchestrator). Probe timer still running on the Pi. History: 2026-10-14 measurement showed idle length is NOT the variable; the A10 has deaf spells where the −42 dBFS poke never opens the gate.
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

## Fix plan 2026-10-18 (Claude; Maz decides the level)

### New facts (checked today)

- **A deaf spell is running now.** Since 10-15 13:20 only 1 of 24 probes opened
  the gate (10-18 03:20 cold, 1413 ms, and its control 5 min later failed). The
  ladder in step 1 can run while it lasts.
- **The poke goes through the user's volume.** Voice volume moves the XVF3800
  hardware `PCM` control (`hw:CARD=Array`, 1 dB/step, 60 = 0 dB), which feeds
  the A10 line-in. The poke therefore reaches the A10 at −42 dBFS + PCM gain:
  −54 at today's 48/60 ("8") and −60 at 42/60 ("7"), which is the deploy
  default and the level July's validation ran at (archived README: "clean probes
  all ran at the user's 42/60"). Volume does **not** cause the deaf spells: the
  gate is deaf now at −54, while July's poke opened it at −60. Still, a fixed
  digital level moves 1 dB per volume step, so at "set volume 3" the poke would
  be 24 dB below its validated level. Over the last 18 days, voice commands only
  set 7–8.
- **The lead-ins are ~8 dB weaker than the poke.** `warmup.wav` is −42 dBFS
  **RMS** noise (peak −30). The chime lead-in (`satellite/src/chime.py`
  `_warmup_lead_in_pcm`) and the piper lead-in (`tts/src/main.rs`
  `generate_lead_in_pcm`) read `warmup_dbfs` as the **peak** of a 3-tone sum:
  −49.8 dBFS RMS (peak −42). So WhatsApp, `say` and the timer chime depend on a
  signal ~8 dB below the one that already fails in a deaf spell.
- `openspec/specs/speaker-warmup` does not pin −42. It requires "enough energy
  … for the amplifier's signal detector to register it within ~1 s" and a signal
  "quiet enough not to be noticed as program material". Deaf spells break the
  first clause, so changing the level is a bug fix (TDD), not a spec change.
- An A10 `getStatusEx` was taken during the deaf spell (fw Linkplay.5.2.818333,
  mcu 211, RSSI −69). No field looks deaf-related.

### Results 2026-10-18: `setPlayerCmd:resume` opens the gate silently (Maz in the kitchen)

All trials ran during the deaf spell at volume 8 (PCM 48/60), using
`probe/a10_trial.py` (run on the Pi as root:
`ssh radiobox-pi 'sudo python3 - ARGS' < a10_trial.py`). Ear test = 0.4 s
boops played through the normal kitchen path.

| Trial | Action | API status | Boops heard |
|---|---|---|---|
| 0 | −42 poke | `stop` for 15 s | 0/2. A closed gate swallows boops, so the ear test is valid |
| A | `setPlayerCmd:switchmode:line-in` → `OK` | `stop`, mode stays 60 | 0/2 |
| B | `setPlayerCmd:resume` → `OK` | `play` at 1002 ms | 2/2 (at +15 s) |
| check | −42 poke after the gate closed | `stop` | (none played) Still deaf, so `resume` does not end the spell |
| B2 | `resume` | `play` at 402 ms | 5/5, boops at +0.5 / 1.5 / 2.5 / 3.5 / 5 s |
| check | −42 poke | `stop` | (none played) |
| B3 | `resume` | `play` at 758 ms | 2/3. The boop sent at t=0, before the command returned at 242 ms, was lost; the +1 s and +2 s boops were heard |

- The A10 made no sound of its own (no click, hiss or prompt) on any `resume`.
- After a `resume` with no further audio, the status fell back to `stop` 83–96 s later.
- The command always answered `OK` within 250 ms (`switchmode` took 682 ms).
  In 2 of 3 trials one status poll timed out (1 s) shortly after the `resume`.
- Sound reaches the room ≤ ~1 s after the command; that figure includes the
  ~0.3 s `podman exec` overhead on the test boops. When the −42 poke works, it
  takes ~1.3 s plus a ~0.6 s status→room lag.
- Volume doesn't matter: the command never touches the audio path.

### Revised fix plan (supersedes the level ladder)

The level ladder is no longer needed: the API opens the gate silently, during a
deaf spell, independent of volume. It was not run.

**Fix: send the A10 `setPlayerCmd:resume` whenever the warm-up runs.**

1. **Satellite, at wake** (`satellite/src/warmup.py`, beside `start_warmup`).
   The wakeword container is `Network=host`, so it can reach the A10 directly.
   In a background thread, send `getPlayerStatus` (~1 s timeout); if
   `mode == "60"` (line-in) and `status == "stop"`, send
   `setPlayerCmd:resume`. Keep it off the wake hot path and never raise. Log
   one line: `warmup.a10_nudge result=sent|skipped|unreachable mode=… status=… ms=…`.
   - The mode guard is load-bearing. In any other mode, `resume` would unpause
     whatever the A10 last streamed by itself (Spotify Connect or AirPlay
     straight to the A10), i.e. play something nobody asked for.
   - Host: reuse `radiobox_a10_eq_host` (`audio-pro.aduki.co.uk`), or better,
     rename it to a general `radiobox_a10_host` for both users. Use HTTPS with
     an unverified context and fall back to HTTP, as
     `crates/radiobox-orchestrator/src/eq.rs` does (the A10 runs
     `securemode=1`). Make the line-in mode value config (`60` today), since it
     is undocumented.
   - Keep the −42 poke. Outside deaf spells it still covers the case where the
     API is unreachable, and it costs nothing.
   - Leave the gate wait as is: the boop goes out ~2.0 s after wake. Worst case
     observed: 0.7 s for the command plus 0.9 s for the flip.
2. **Timer chime** (satellite `chime.py`): call the same helper before the
   chime plays.
3. **Spoken output without a wake** (WhatsApp, `say`): nudge from the
   orchestrator through the existing `eq.rs` A10 client before dispatch. Keep
   the piper lead-in.
4. Tests first. Satellite: a stub HTTP server in a thread. Assert that
   `resume` is sent only on mode 60 + `stop`; that it is skipped on `play` and
   on other modes; that an unreachable host raises nothing and `start_warmup`
   still returns at once; and that the log line is written. Rust: follow the
   existing `eq.rs` test pattern.
5. `make test-local` → `make test-all` → Pi deploy from a clean jj workspace.

**Can start now, no code needed:** add a `resume` arm to the Pi probe. Keep
the −42 arm as the deaf-spell detector, then run `resume` 3 min later. Both
arms are silent. A week of unattended data shows whether `resume` works on
every deaf spell, in parallel with the implementation.

**Verify in prod:** the probe's `resume` arm reaches `play` on every arm,
deaf spells included. Cold turns log `warmup.a10_nudge result=sent`. The first
wake of each day goes from `late_boop_gated` to a dispatched command. Do 03's
deferred check in the same pass. Then stop the timer, remove the Pi scripts,
and archive 02 and 03.

**Lower priority (not blocking):**
- Lead-in level mismatch: the chime and piper lead-ins are ~8 dB RMS under the
  poke. Now only a cleanup, since it only matters when the API is unreachable.
- Volume compensation: moot on the API path.

**Ruled out (don't re-try):**
- `switchmode:line-in`: answers `OK`, does nothing.
- Gate-confirmed boop on its own, or a longer wait or lead-in: in a deaf spell
  the gate stays shut.
- User volume as the cause of the deaf spells.
- The louder poke was never tested. It is not needed unless `resume` stops
  working.

## Comments

### 2026-10-18 (Claude): resume probe installed, satellite nudge implemented + VM-gated (not deployed to the Pi)

**Probe.** `probe/a10_gate_probe.py` gained a third arm, installed on the Pi
(`/home/mazhewitt/a10_gate_probe.py`; the transient timer runs it unchanged).
Five minutes after the control, if the A10 is `stop` on mode 60, the arm sends
`setPlayerCmd:resume` (no audio) and records `kind:"resume"`, `first_play_ms`
and `api_resp`. Dry run: `play` at 562 ms. Read the results with:
`... | jq -c 'select(.kind=="resume") | {ts,first_play_ms,api_resp}'`.
A deaf tick is one where the cold/control arms just before show
`first_play_ms: null`.

**Satellite (plan items 1 and 2).**
- New `satellite/src/a10_gate.py`: `nudge(cfg)` starts a daemon thread that
  sends `getPlayerStatus`, then `setPlayerCmd:resume` only on
  `status=stop` + `mode=60`. It logs
  `warmup.a10_nudge result=sent|skipped|error` (`error` at WARNING), uses
  HTTPS with an unverified context for a bare host, and never raises.
- Called from `warmup.start_warmup` (wake and follow-up windows) and from the
  `/chime/start` handler before the chime plays. It has its own flag, independent
  of `warmup_enabled`.
- Config: `RADIOBOX_A10_GATE_NUDGE_ENABLED` and `RADIOBOX_A10_HOST`. In
  group_vars, `all.yml` has it off with an empty host; `pi.yml` turns it on
  with `a10_host: "{{ radiobox_a10_eq_host }}"`.
- Added to `pyproject.toml` `py-modules`.
- Tests: `satellite/tests/test_a10_gate_nudge.py` (12, using
  pytest-httpserver as a stub A10) and `A10GateNudgeDeployTests` in
  `deploy/_lib/tests/test_satellite_defaults.py` (3). Red before, green after.
  All 10 mutants were killed: mode guard, status guard, enable flag, host
  required, background thread, WARNING level, https default, start_warmup
  wiring, chime wiring, env name.
- `make test-local` exit 0.
- From inside the real Pi wakeword container,
  `https://audio-pro.aduki.co.uk/...getPlayerStatus` answered in 138 ms, so
  DNS, TLS and the network path all work.

**VM gate.** `deploy-vm` passed (failed=0, healthy). Checked inside the VM
container: `a10_gate` is present, `start_warmup` calls it, and the env renders
`RADIOBOX_A10_GATE_NUDGE_ENABLED=false` with an empty host, as intended. In
`test-vm`, every leg passed (verify probes, the wake-word fixture round-trips
through `start_warmup`, play/stop, podcast, follow-up and episode e2e) except
the known `search-improvements/17` resolver test ("nonexistent brand" → 200).
That failure is live data and the resolver image is untouched by this change.
`origin/main` already carries a test fix for it (03f15b85).

**Rebased + re-verified (2026-10-18).** The local line was rebased onto
`origin/main` (it had diverged on 10-02; the duplicate sops commit came out
empty and was dropped). On the combined tree:
- `make test-local` exit 0.
- `deploy-vm` failed=0.
- `test-vm`: every leg passed. The episode-topic e2e failed once, because a
  live false wake via the Fusion mic superseded the test turn (filed as
  `.scratch/vm-test-suite-gaps/04`); it passed on an immediate re-run, as did
  the resolver integration leg (9/9).

**Deployed to the Pi 2026-10-18 16:48Z** from clean `main` (`b1f573a4`;
wakeword image `v1.0.0-abe4ffc`). In the container: `a10_gate` present,
`RADIOBOX_A10_GATE_NUDGE_ENABLED=true`, `RADIOBOX_A10_HOST=audio-pro.aduki.co.uk`.
`make verify-pi`: ok=83 failed=0. First real wake 17:37:35Z: the nudge was sent
during a cold stop+60 (`result=sent reply=OK ms=556`), and the deferred "right you
are" ack played 2.3 s later. The re-wake 5 s later logged `result=skipped
status=play mode=60` (gate still open). Neither turn reached a command, but for
reasons unrelated to the gate: turn 1's capture closed after 750 ms
("put eggs on the..."), and turn 2's "i always put bread on the shopping list" went
`voice.intent ok:false` → silent, *after* the "will do" ack had played.

**Prod truth, day 1 (2026-10-19): it works.** The user reports an immediate
response both this morning and this evening. Both were first wakes after a
long idle, in a deaf spell that is still running:

| wake (UTC) | idle since last turn | nudge | turn |
|---|---|---|---|
| 04:56:23 | ~11 h | `sent reply=OK ms=564` | "play radio 4" → bbc (regex claim) |
| 05:09:24 | 13 min | `skipped status=play` | "stop playing" → playback-control |
| 16:11:31 | ~11 h | `sent reply=OK ms=562` | "play radio 4" → bbc (regex claim) |

Before the fix, the boop was missed 9/9 times after ≥3 h idle.

The probe's resume arm agrees. In all four cycles since it went in
(10-18 20:40Z → 10-19 14:50Z), the −42 dBFS poke failed to open the gate
(cold and control `first_play_ms=null`), and the API `resume` 5 min later
flipped it to `play` in 412–458 ms, 4/4.

The two failed turns on 10-18 are filed separately:
`.scratch/satellite-post-wake-endpointing/02` (300 ms tail cut "put eggs on
the...") and `.scratch/deferred-ack-then-silence/01` ("will do", then a
silent weak-wake no-route).

**Still owed:**
- Plan item 3: split to `04-orchestrator-a10-nudge-before-unprompted-speech.md`.
- Prod verification (re-check after 2026-10-25):
  - `warmup.a10_nudge result=sent` on cold wakes;
  - first wake of the day reaches a command;
  - the probe's resume arm keeps working through deaf spells.

## Comments

### 2026-11-10 (scratch-loop measurement)

## Method

Everything was read-only. Nothing on the Pi, the NAS or in the repo was changed, and a10-gate-probe.timer is still running. Two independent runs were done and then reconciled. Their scratch data is in /private/tmp/claude-501/-Users-mazhewitt-projects-radiobox/42fa9ec9-1d1a-4ca8-8647-601865d1e20b/scratchpad/ (Run B: wk.log, orch.log, probe.ndjson, w03.log, wakes.py, probe.py) and in /private/tmp/claude-501/-Users-mazhewitt-projects-radiobox/42fa9ec9-1d1a-4ca8-8647-601865d1e20b/scratchpad/m/ (Run A: wake.ndjson, orch.ndjson, probe.ndjson, journal_warmup.txt, rows.ndjson, scripts/pull.py, scripts/wakes.py).

1. **Wake and turn events.** Run A took them from Loki (http://192.168.1.9:3100, query_range, 6 h chunks, 2026-10-18T22:00Z → 11-10T23:59Z, no chunk hit the limit). The selectors were `{unit="radiobox-wakeword.service"}` and `{unit="radiobox-orchestrator.service"}`, each filtered for the wake, warmup, boop, capture, dispatch and orch.recv lines. Run B took them independently from the Pi journal (`journalctl -u radiobox-wakeword` / `-u radiobox-orchestrator`, since 2026-10-18 12:00 UTC). Both sources gave the same 37 rows and the same turn_ids.
2. **How each wake was scored.**
   - **Which wakes count:** each accepted `wake detected` line. Verifier-rejected wakes don't log one.
   - **Idle:** the time since the previous accepted wake.
   - **Day:** the local day (Europe/Zurich).
   - **Rows kept:** the first wake of each local day, plus every wake with idle ≥ 3 h.
   - **turn_id:** taken from the `wake.capture` span.
   - **Nudge:** the first `warmup.a10_nudge` line after the wake.
   - **Outcome:** `wake.no_speech_after_boop` counts as missed. An `orch.recv` span that carries a `skill` counts as a command. Otherwise the outcome is the orch.recv attrs plus the post-ASR transcript.
3. **Probe.** `ssh radiobox-pi 'sudo cat /var/lib/a10-gate-probe/results.ndjson'` (365 lines). Rows were grouped into cycles of cold, control and resume, keeping cold ts in [2026-10-19, 2026-11-11) UTC. A cycle is deaf when cold and control first_play_ms are both null.
4. **Issue 03.** Read from the Pi journal: `journalctl -u radiobox-wakeword -g 'warmup\.(started|ended|failed|superseded)|starting detector|Started|Stopped|Main process exited'`. Each `warmup.started` was paired with its end line by matching `dur_ms` to the elapsed time.
5. **Cross-checks.** Loki `count_over_time` over 23 d gives `warmup.a10_nudge` sent 58 / skipped 106 / error 3, which matches the journal exactly. Loki line volume on the days with no wakes (10-25, 10-26 and 10-27) was about 8.6–8.8k lines per day, so log shipping was up.

## (1) First wake of each day and every wake after ≥ 3 h idle (2026-10-19 → 11-10)

Times are shown local (CEST before 10-25, CET after) and UTC.

| day | local | UTC | idle h | first of day | turn | a10_nudge | late boop | outcome |
|---|---|---|---|---|---|---|---|---|
| 10-19 | 06:56:23 | 04:56:23Z | 11.3 | Y | 23053221 | sent OK 564 ms | no | bbc |
| 10-19 | 18:11:31 | 16:11:31Z | 11.0 | | 60ea4daf | sent OK 562 ms | no | bbc |
| 10-20 | 08:07:23 | 06:07:23Z | 9.7 | Y | efb63c23 | sent OK 555 ms | no | bbc |
| 10-20 | 15:50:39 | 13:50:39Z | 3.1 | | 811b2c6e | sent OK 407 ms | no | spotify |
| 10-21 | 07:54:06 | 05:54:06Z | 15.7 | Y | d904635f | skipped status=play (5288 ms) | no | bbc |
| 10-21 | 20:06:15 | 18:06:15Z | 12.0 | | 9b8e56a5 | sent OK 566 ms | no | waste-collection |
| 10-22 | 09:27:54 | 07:27:54Z | 13.4 | Y | 5437d840 | sent OK 282 ms | no | spotify |
| 10-23 | 00:01:15 | 10-22 22:01:15Z | 13.9 | Y | 7f3912ba | sent OK 588 ms | no | bbc |
| 10-23 | 07:52:21 | 05:52:21Z | 7.6 | | d7ad7259 | sent OK 320 ms | no | bbc |
| 10-23 | 13:42:37 | 11:42:37Z | 5.2 | | 0d9ab139 | sent OK 624 ms | no | weather |
| 10-24 | 17:32:14 | 15:32:14Z | 27.8 | Y | 3311ac66 | sent OK 316 ms | yes (gated 1455 ms) | **wake.no_speech_after_boop** |
| 10-27 | 08:13:43 | 07:13:43Z | 63.6 | Y | dcfe77cf | sent OK 468 ms | no | shopping-list |
| 10-27 | 18:05:07 | 17:05:07Z | 9.9 | | f69985d0 | sent OK 312 ms | no | bbc |
| 10-28 | 07:40:23 | 06:40:23Z | 12.2 | Y | c094824e | sent OK 373 ms | no | bbc |
| 10-28 | 19:59:53 | 18:59:53Z | 11.8 | | f4356ac1 | sent OK 479 ms | no | shopping-list |
| 10-29 | 07:50:21 | 06:50:21Z | 11.8 | Y | f49d0b5c | sent OK 373 ms | no | bbc |
| 11-01 | 09:55:42 | 08:55:42Z | 72.7 | Y | 900ff240 | sent OK 351 ms | no | shopping-list |
| 11-01 | 14:33:43 | 13:33:43Z | 4.6 | | 16b42b5f | sent OK 1704 ms | yes (gated 1445 ms), speech 768 ms | probable false wake (verifier 0.649): transcript "i don't like it at all, but you know, it's fine…" → weather pick ok:false → no_speech (teaching) |
| 11-02 | 06:57:49 | 05:57:49Z | 10.5 | Y | 7ac42bd7 | sent OK 437 ms | no | bbc |
| 11-02 | 17:26:51 | 16:26:51Z | 9.8 | | d30e406b | skipped status=play | no | shopping-list |
| 11-03 | 07:02:11 | 06:02:11Z | 12.0 | Y | 987dabb3 | sent OK 499 ms | no | bbc |
| 11-03 | 11:14:29 | 10:14:29Z | 3.3 | | 476069f4 | sent OK 382 ms | no | bbc |
| 11-03 | 17:35:41 | 16:35:41Z | 6.1 | | cd22a6e6 | sent OK 672 ms | no | bbc |
| 11-04 | 07:50:20 | 06:50:20Z | 13.1 | Y | ef4cc2fd | sent OK 753 ms | no | bbc |
| 11-04 | 14:07:37 | 13:07:37Z | 3.7 | | 68baf71b | sent OK 431 ms | no | shopping-list |
| 11-05 | 06:53:10 | 05:53:10Z | 11.5 | Y | 69fcb154 | sent OK 493 ms | no | bbc |
| 11-05 | 18:37:44 | 17:37:44Z | 10.8 | | d2f8c2ae | sent OK 202 ms | no | bbc |
| 11-06 | 19:30:08 | 18:30:08Z | 24.0 | Y | 67f4a11d | sent OK 512 ms | no | spotify |
| 11-07 | 18:45:58 | 17:45:58Z | 21.2 | Y | 957a356e | skipped status=play | no | bbc |
| 11-08 | 09:21:29 | 08:21:29Z | 14.3 | Y | fa664967 | sent OK 198 ms | no | bbc |
| 11-08 | 14:47:26 | 13:47:26Z | 3.3 | | 42a3f4e0 | skipped status=play | no | bbc |
| 11-08 | 22:00:48 | 21:00:48Z | 3.3 | | 865eec78 | sent OK 293 ms | no (same breath) | "turn the lights off" → aggregator_fallthrough, intent ok:false → teaching; retry 14 s later → control_lights |
| 11-09 | 07:12:34 | 06:12:34Z | 9.2 | Y | a90273a1 | sent OK 379 ms | no | bbc |
| 11-09 | 18:32:50 | 17:32:50Z | 10.8 | | ecac369f | sent OK 409 ms | no | bbc |
| 11-09 | 22:16:30 | 21:16:30Z | 3.5 | | d2381c22 | sent OK 315 ms | no | spotify |
| 11-10 | 07:16:47 | 06:16:47Z | 8.9 | Y | d75dcadc | sent OK 347 ms | no | bbc |
| 11-10 | 16:37:47 | 15:37:47Z | 8.7 | | 3faef30a | sent OK 230 ms | no | shopping-list |

There was no accepted wake on 10-25, 10-26, 10-30 or 10-31: only verifier rejections, and log shipping was up.

**Summary.**
- **Nudge on these 37 wakes:** sent 33 (all reply=OK), skipped 4 (status=play, gate already open), error 0.
- **Reached a command:** 34 of 37. First wake of the day reached a command on 18 of 19 days. The one miss is 10-24 15:32Z after 27.8 h idle.
- **Late boops after ≥ 3 h idle:** 2, compared with 0 of 9 heard before the fix.
  - 10-24 15:32Z: missed.
  - 11-01 13:33Z: the post-boop listen captured speech, so the boop path worked. The speech was conversation, not a command.
- **35 of 37 wakes said the command in the same breath** as the wake phrase, so they never depended on hearing the boop.
- **Late boops after < 2 h idle (context):** 15 heard, 8 missed.
- **Nudge results across all wakes in the window** (includes follow-up calls): sent 58, skipped 106, error 3. All 3 errors were A10 API timeouts at 10-24 15:39:54–15:40:13Z, on warm wakes.
- **Cold wakes in deaf spells:** about 13, judged from the nearest probe cycles. All were nudged, and all reached a command except the 11-01 13:33Z probable false wake.

**10-24 15:32Z detail.**
- Timeline after the wake:
  - nudge sent and answered OK at +316 ms;
  - `wake.late_boop_gated wait_ms=1455`;
  - post-boop listen opened at +2.25 s, which is 1.94 s after the nudge reply;
  - VAD heard nothing for 5.8 s → `no_speech_after_boop`.
- It was not in a deaf spell: the probes at 09:35Z and 18:45Z both opened.
- About 6 minutes later the A10 was back on `stop`. A burst of retries followed, with 3 nudge API timeouts and orch.tts.error on 4 turns. That points to the A10 network being flaky, not the gate.
- The logs can't tell whether the user didn't hear the boop or it was a false wake that nobody followed up. Clip 20261024T153214Z_3311ac66… would settle it.

## (2) Probe cycles per UTC day, 2026-10-19 → 11-10

Format: `HH:MMZ cold/control/resume` in first_play_ms. null means the gate never opened within 15 s. "not run" means the gate was still open, the A10 was off line-in, or the box was used in between.

| UTC day | cycles | deaf | resume → play | detail |
|---|---|---|---|---|
| 10-19 | 4 | 4 | 4/4 | 02:40 null/null/412; 08:40 null/null/458; 14:40 null/null/427; 23:25 null/null/438 |
| 10-20 | 3 | 3 | 3/3 | 05:25 null/null/654; 17:15 null/null/432; 23:15 null/null/468 |
| 10-21 | 4 | 1 | 4/4 | 05:15 null/null/572; 11:15 1169/1139/413; 17:15 1295/1270/1604; 23:15 1269/1139/405 |
| 10-22 | 3 | 0 | 3/3 | 05:15 1331/1176/362; 11:15 1407/1365/441; 17:15 1367/1774/676 |
| 10-23 | 4 | 0 | 3/3 | 01:20 1154/1503/1673; 09:35 1293/1449/639; 15:35 3142/930/443; 21:35 1457/1361/not run |
| 10-24 | 3 | 0 | 3/3 | 03:35 1354/1407/624; 09:35 1594/1414/461; 18:45 1338/1244/835 |
| 10-25 | 4 | 0 | 4/4 | 00:45 1133/1810/397; 06:45 1253/1499/419; 12:45 1387/1845/640; 18:45 1372/1346/661 |
| 10-26 | 4 | 0 | 4/4 | 00:45 1408/2844/1609; 06:45 1557/1288/480; 12:45 1538/1632/350; 18:45 1835/null/569 |
| 10-27 | 4 | 0 | 4/4 | 00:45 1061/2026/2540; 06:45 1709/1860/431; 12:45 1429/1632/273; 21:35 1770/1009/426 |
| 10-28 | 4 | 0 | 4/4 | 03:35 1959/1101/715; 10:15 null/1150/1349; 16:15 1236/1435/465; 22:15 1356/1573/666 |
| 10-29 | 4 | 0 | 4/4 | 04:20 1085/1220/357; 11:20 1229/1372/513; 17:20 1723/1361/668; 23:20 1444/1927/322 |
| 10-30 | 4 | 0 | 3/3 | 05:20 1274/2466/441; 11:20 2027/1367/399; 17:20 1617/1173/not run; 23:20 1714/1409/487 |
| 10-31 | 4 | 0 | 4/4 | 05:20 1555/1370/377; 11:20 1549/1268/457; 17:20 1318/1515/396; 23:20 1576/null/456 |
| 11-01 | 3 | 1 | 2/2 | 05:25 1352/—/not run; 12:00 null/null/226; 22:30 1317/1264/386 |
| 11-02 | 3 | 0 | 3/3 | 04:30 1081/1510/831; 10:30 1372/1254/489; 21:05 1295/1239/466 |
| 11-03 | 4 | 1 | 4/4 | 03:05 1186/1246/444; 10:00 1565/1493/346; 16:00 1244/1061/497; 22:00 null/null/487 |
| 11-04 | 3 | 2 | 3/3 | 04:00 null/null/440; 12:30 null/null/412; 21:25 1446/1214/352 |
| 11-05 | 4 | 0 | 4/4 | 03:25 1345/null/381; 09:50 1207/1382/360; 15:50 1349/1247/779; 21:50 1433/1348/354 |
| 11-06 | 4 | 0 | 4/4 | 03:50 1402/1277/237; 09:50 1221/1257/366; 15:50 1477/1299/432; 23:40 1270/1172/336 |
| 11-07 | 4 | 1 | 3/3 | 05:40 1307/1489/1411; 11:40 2101/1443/371; 17:40 1248/1554/not run; 23:40 null/null/341 |
| 11-08 | 3 | 1 | 3/3 | 05:40 null/null/376; 13:35 1275/1286/344; 20:45 1275/1214/340 |
| 11-09 | 3 | 2 | 3/3 | 02:45 1244/1115/453; 09:50 null/null/397; 15:50 null/null/784 |
| 11-10 | 3 | 3 | 3/3 | 00:25 null/null/378; 09:55 null/null/365; 21:05 null/null/362 |

**Totals.**
- 83 cycles: 82 with a control arm and 79 with a resume arm.
- Resume arm: api_resp=OK and the A10 flipped to play in **79 of 79**. Median 440 ms, range 226–2540 ms, 6 of 79 over 1 s.
- **Deaf cycles: 19 of 83.** Resume flipped to play in all 19 (226–784 ms).
- Other −42 dBFS misses: cold only, 10-28 10:15Z; control only, 10-26 18:45Z, 10-31 23:20Z and 11-05 03:25Z.
- When the gate opened: cold took 1061–3142 ms (typically 1.2–1.6 s) and control 930–2844 ms.
- pw-play returned rc 0 with empty stderr on every arm.
- Deaf spells (UTC): 10-19→10-21 05:15, 11-01 12:00, 11-03 22:00→11-04 12:30, 11-07 23:40→11-08 05:40, and 11-09 09:50→now (still deaf at 11-10 21:05Z).

## (3) Issue 03: does every warmup.started get an end line? (Pi journal, radiobox-wakeword)

| window | warmup.started | ended rc=0 | superseded rc=-9 | failed | starts with no end line |
|---|---|---|---|---|---|
| 2026-10-18 16:48Z deploy → 11-10 | 165 | 54 | 111 | 0 | **0** |
| 2026-10-12 10:00Z (journal start) → 11-10 18:04Z | 240 | 81 | 159 | 0 | **0** |

The wider window covers four container lifetimes: PIDs 2675909, 911626 (10-18 deploy), 3747232 (10-22 22:15Z) and 2043409 (11-01 21:57Z). Each start has exactly one end line whose dur_ms matches the elapsed time.
- Seven start/end pairs overlap: a superseding wake's `started` logs a few ms before the reaped process's `superseded` line.
- The unit restarts on 10-23 00:13 and 11-01 22:56/22:57 left no orphan start.
- Loki's daily counts agree: started = ended + superseded on every day.

**Issue 03's acceptance is met in prod.**

## Caveats

- **Idle definition:** idle is measured from the previous accepted (verifier-passed) wake. A10 playback and verifier-rejected wakes in between don't reset it. A nudge result of `skipped status=play` shows that the gate was already open.
- **Day boundaries:** "first wake of day" uses the Europe/Zurich local day; the probe table uses UTC days.
- **Commands vs. what the user heard:** "reached a command" means orch.recv carried a skill. It doesn't prove the reply was heard; 24 orch.tts.error turns in the window, clustered on 10-22, 10-24 and 11-08, are a separate issue.
- **10-24 15:32Z can't be called from the logs:** it may have been a boop that wasn't heard or a false wake. The clip 20261024T153214Z_3311ac66… has not been listened to; the NAS corpus isn't mounted on this Studio.
- **11-01 13:33Z** was probably a false wake: verifier 0.649 against the 0.62 threshold, and the transcript is conversation. The boop-then-listen path worked mechanically. The clip has not been label-checked.
- **11-08 21:00Z** was routing, not the gate: the transcript was right and the aggregator fell through.
- **Few cold wakes tested the boop:** only 2 of 37 relied on the boop being heard. The fix is proven on the gate-opening side (resume 79/79, including 19/19 deaf), but post-boop audibility after a long idle has n=1, and that one is undecided.
- **Deaf-spell overlap is approximate:** it is inferred from the nearest probe cycle, and probes run at most every 6 h. No cold wake fell inside the 90–139 s a probe holds the gate open.
- **Journal coverage:** the Pi journal for this unit starts 2026-10-11 because of rotation. The 10-02 deploy that first shipped 03's code isn't covered, but three later deploys are.
- **Still with the human:**
  - stop and disable a10-gate-probe.timer;
  - remove /home/mazhewitt/a10_gate_probe.py, the a10_trial script and /var/lib/a10-gate-probe;
  - optionally listen to the 10-24 clip;
  - archive 02 and 03.

Discrepancies: The two runs agree on every headline count: 37 cold wakes; nudge 33 sent / 4 skipped / 0 error; first wake of the day reached a command on 18 of 19 days; probe 83 cycles, 19 deaf, resume reached play 79/79 (19/19 in deaf cycles); window-wide nudge totals 58/106/3; issue 03 has 0 starts without an end line. The apparent differences resolve from the runs' own scratch data, so no new Pi or Loki query was needed:

1. **Issue 03 counts.** Run A has 240/81/159 and Run B has 165/54/111. The windows differ: A starts 2026-10-12 (journal start) and B starts at the 10-18 16:48Z deploy. When A's journal_warmup.txt is cut to B's window, it gives exactly 165 started / 54 ended / 111 superseded / 0 failed. Both runs are correct.
2. **Probe per-day tables.** A buckets cycles by UTC day and B by local day, and B's deaf-cycle times are local (UTC+2 before 10-25, UTC+1 after). Mapped back to UTC, the 19 deaf cycles, the 1 cold-only miss (10-28 10:15Z), the 3 control-only misses (10-26 18:45Z, 10-31 23:20Z, 11-05 03:25Z) and the 4 cycles without a resume arm are the same cycles in both runs.
3. **11-01 13:33Z (turn 16b42b5f): Run A's reading is wrong, Run B's is right.** Run A calls it a heard boop followed by an LLM intent failure. Run B calls it ambient speech. The orchestrator journal shows post-ASR transcript = "i don't like it at all, but you know, it's fine. nothing wrong with it." The wake's verifier_score was 0.649, against an enforce threshold of 0.62. So the post-boop listen worked mechanically (768 ms of speech), but this was most likely a false wake with conversation captured after it. It is not a user command that failed intent. The nudge on this wake took 1704 ms and replied only about 0.55 s before the post-boop listen began.
4. **10-24 15:32Z: how long before the boop the nudge replied.** Run A says the boop was at about +1.9 s and Run B says the nudge replied about 1.7 s before the boop. The journal shows the nudge reply at 15:32:14.425 (+316 ms) and the late boop gated at 14.654 (wait_ms=1455). The post-boop listen opened at 16.361 (wake_to_command_gap 2254 ms). The nudge therefore replied 1.94 s before the post-boop listen. Neither run is materially wrong.
