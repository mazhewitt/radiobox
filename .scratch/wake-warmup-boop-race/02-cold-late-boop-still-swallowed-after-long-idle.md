# Cold late-boop is still swallowed after a long idle — first wake of the day is silently abandoned

Status: ready-for-agent (after 2026-10-25): FIXED. Deployed to the Pi 2026-10-18 and prod-confirmed by ear 10-19 (the probe shows the poke opening the gate 0/4 times and API resume 4/4). Remaining: once the prod week is out, re-check the first wake of each day plus the probe's resume arm. Then stop `a10-gate-probe.timer`, remove the Pi scripts, and archive 02 + 03. Plan item 3 split to `04`. — was: ready-for-agent: fix found 2026-10-18. `setPlayerCmd:resume` on the A10 opened the gate silently 3/3 times during a deaf spell (Maz confirmed by ear). Implement the "Revised fix plan" (satellite nudge at wake, mode-60 + stop guard; then chime and orchestrator). Probe timer still running on the Pi. History: 2026-10-14 measurement showed idle length is NOT the variable; the A10 has deaf spells where the −42 dBFS poke never opens the gate.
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
