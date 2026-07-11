# First audio of a turn is clipped/silent after sustained silence ("…eather, Tomorrow in Küsnacht")

Status: ARCHIVED (2026-07-11). Fix `wake-speaker-warmup` SHIPPED + ENABLED on the Pi. Asset validated against the real cold gate: −42 dBFS reopens it in ~1.18 s (inaudible), gate re-arms 139 s after signal end (skip window 90 s) — see `a10-rearm-clean.txt`/`a10-rearm-final.txt` and `2026-07-11-1130-warmup-42dbfs-cold-poll.txt`. Pi-side probe scripts (v3–v9 + mode-watch) preserved under `pi-probe-scripts/` and removed from `/home/mazhewitt/` on the Pi. Still open: opportunistic live end-to-end confirmation (tasks 4.3/4.4) on the next overnight-cold turn via a phone recording + the wav-skill (no Pi probe needed — digital-vs-analog is settled).

Prior status: promoted (2026-07-10) → `openspec/changes/wake-speaker-warmup/`. ROOT CAUSE FOUND: loss is ANALOG, downstream of PipeWire. The digital sink output is complete and on time (sink-monitor capture of a real clipped turn); the A10's line-in is signal-sensing-gated — its API status flips stop→play ~1 s after signal starts, and the room unmutes ~1.4–2 s after first signal, hard-step. Fix direction: warm-up poke at wake (user's idea, now validated) — see "Fix" below. Re-arm-time watcher running on the Pi (`a10-mode-watch` unit → `~/a10-mode-watch.txt`).
Reported: 2026-07-08
Reporter: mazda

## Symptom

After the kitchen has been quiet for a while, the first spoken output of a
voice turn loses its head: "hey jarvis, what's the weather like tomorrow?" →
silence until "…eather, Tomorrow in Küsnacht…". User reports it happens
**every time after sustained silence**; immediate follow-up turns are fine.
Confirmed live twice during this investigation:

- 2026-07-08 22:33 — WhatsApp-text turn, **piper TTS** head clipped (~12 min
  idle, mixer at 60/60, 13 min after an engine restart).
- 2026-07-09 07:38 — voice turn "play radio 4", **satellite canned WAV**
  ("Playing Radio 4") head clipped → heard "…Radio 4" (~33 min idle, mixer
  42/60, concurrent 12.9 s Chromium tier-2 resolve).

Two different playback paths clip, so it is not a single producer's bug.

## Ruled out — each with a live measurement

| Hypothesis | Evidence against |
|---|---|
| PipeWire/WirePlumber/ALSA suspend | kitchen sink `running` 24/7, `node.always-process=true`, suspend hook disabled engine-wide (verified in live `pw-dump`) |
| XVF USB autosuspend | udev rule in place; no re-enumeration in the incident windows (dmesg) |
| A10 amp sleeps on a timer | acoustic probes after 28 min / 30 min / 2 h / **6 h 50 m** idle: tone AND real piper speech audible from the first phoneme (mic capture vs wall-clock markers, ±30 ms) |
| Weak signal / mixer level | clean probes all ran at the user's 42/60 (−18 dB); one clip happened at 60/60 |
| Hardware mixer or mute-switch racing (duck) | 50 ms `amixer` trace across a full real `/listen` turn: 441 samples, all `42,42`; duck is mpv-software-only (`resolver/src/hostVolume.ts` header) |
| PipeWire graph rate switch (44.1↔48 k) | turn audio is 22.05 kHz (canned + piper voice) → resampled, no switch; probes with 48 k tone clean |
| Producer CPU starvation (no RT in piper/wakeword containers) | 8× busy-loop load: sink-monitor byte-perfect, room-audible. **Real Chromium tier-2 resolve storm**: same — monitor perfect, tone audible in-room from first 50 ms |
| Real `/listen` turn machinery | v7: full `/listen` weather turn after 45 min idle — deferred ack + long piper TTS audible from onset (monitor + mic agree) |
| Real wake-path first sound | v8: real "hey jarvis" after 62 min idle — the re-listen boop rendered AND was audible on time |

Also checked: zero sink xruns (`pw-top` ERR=0) across both real clip events;
no satellite playback-fallback warnings (`pw-play failed` never logged).

## 2026-07-09 18:57 — first measured real clip (phone recording)

User turn "hey jarvis, play radio 4" after ~28 min of kitchen quiet; only
"four" of the canned "Playing Radio 4." was heard. Phone recording analyzed
with the upgraded wav-skill (`2026-07-09-1857-{play-radio4-clipped.m4a,
report.json,timeline.png}` in this directory). Journal anchors: wake detected
16:57:08.447Z (conf 0.885, vad_speech_ms=928 — the v8 vad=0 anomaly did NOT
recur), wake.capture span end 16:57:09.7215Z, `ack.cancelled_by_result
reason=play_canned` (= playback dispatch) 16:57:10.2837Z → expected room
onset ~560 ms after command end.

Measured (`tts_head_latency` FAILED, exit 1 — the new check works):

- Acoustic onset 1900 ms after command end vs 560 ms expected → **~1340 ms of
  head never reached the room** (±~0.3 s from VAD endpoint hang + pw-play
  startup; consistent with hearing only "four" of a 1.11 s-audible phrase).
- **Onset is a hard step**: room at the phone's noise floor (−62…−67 dBFS)
  through the entire missing-head window, then −61 → −30 dB within ONE 10 ms
  hop at 4.42 s. No ramp, no fade-in, no click/pop.
- **The tail landed on schedule**: audible end ~4.62 s ≈ dispatch + startup +
  phrase duration. A late-but-complete playback would have ended ~1.2 s later
  and been heard in full. So the playback pipeline ran on time — the head was
  MUTED/dropped downstream of the producer, then hard-unmuted.
- xcorr check returned UNRELIABLE (quality 0.0) — expected: only ~200 ms of
  audible tail survives the 10 % edge trims; the latency check is the decisive
  one at this severity.

Constraint this adds: whatever eats the head does so **while the stream plays
on time** — a mute-style loss (digital mute in the XVF output path, XVF DAC
unmute, or A10 input-stage gate), not a scheduling/startup delay. Still
unexplained: acoustic probes (incl. first-sound-after-6h50m-idle) never
trigger it, only real turns do.

## 2026-07-10 07:36 — the decisive instrumented turn (sink monitor + phone)

v9 recorders (`a10-probe-v9.sh` — stops on *dispatched* turn, immune to ghost
wakes) armed 07:17:40; user turn "play radio 4" at 07:36:04 after ~45 min
playback silence; user heard the same clip ("four"). Artifacts here:
`2026-07-10-0736-{mon-trim.wav,report.json,play-radio4-clipped.m4a}`.

- **Digital sink output (mon): COMPLETE.** Tick cue 60 ms at trim 9.98 s, full
  "Playing Radio 4." from 10.50 s with natural decay to 11.72 s, −14 dB, zero
  gaps. PipeWire/producers fully exonerated.
- **Room (phone, no AEC): identical clip.** ~1400 ms head missing
  (`tts_head_latency` FAIL: onset 1950 ms vs 543 ms expected), dead noise
  floor (−59 dBFS) through the mute window — the tick is inaudible too —
  then a <10 ms hard step for the last ~250 ms ("four").
- ⇒ the loss is between the XVF3800 USB playback path and the A10 driver:
  analog-side.

**A10 signal-sense confirmed by API** (09:01): with the kitchen >1 h idle,
`getPlayerStatus` = `mode 60 / status stop`; polling at 4 Hz while playing the
3 s test tone through the normal chain, status flipped `stop`→`play` **~1 s
after signal onset** and lingered in `play` ≥11 s after the tone ended. The
"sleep: never" app setting does not disable this input-stage signal gate.
Timing fits both measured clips: first digital signal (tick) → room unmute
≈ 1.9–2.0 s on both days.

**kitchen_mic false-negative warning (retroactive):** in the same turn the
AEC'd kitchen_mic showed the *head* strongly (unconverged AEC passing
reference bleed) and *suppressed* the audible tail (converged) — inverted
room truth. Any earlier probe verdict based only on kitchen_mic
("audible from first phoneme") is unreliable; only the human-verified probes
(21:57/23:10 tones) genuinely tested the room. The "probes never reproduce
it" mystery is therefore partly dissolved; the 21:57 clean tone after ~28 min
idle vs the 18:57 clip after ~28 min idle remains unexplained until the
re-arm threshold is known (watcher running).

## Fix (recommended, not yet implemented)

Warm-up poke at wake (user's proposal, now validated): on wake detection the
satellite plays a quiet/sub-audible KEEP-ALIVE into the kitchen sink for
~3–4 s (or until result playback starts). Wake→reply is ≈1.8–2.5 s and the
A10 opens ≈1–2 s after signal onset, so a poke at wake opens the gate just in
time. Prefer low-level shaped noise or ~40 Hz over 10–15 Hz (HPFs may strip
infrasonics; the detector needs to *see* signal). The 60 ms tick is proven
insufficient (inaudible in room, gate stayed shut). Alternative: permanent
inaudible keep-alive stream (interval < the measured re-arm time); more
invasive, holds the A10 in `play` forever.

## What has NOT been reproduced/instrumented yet

A **real, complete wake turn with TTS** under recorders. v8 caught a real wake
but it was a no-speech bail (user got interrupted by a phone call — VAD saw
0 ms speech; only the boop played, cleanly). The two real clips happened
un-instrumented. Every ingredient tested in isolation is clean; the bug has
only ever appeared when all of them run together on a genuinely cold system.

Open sub-question from v8 (may be its own issue): wake fired at 0.963 but
`vad_speech_ms=0` across initial + 3 s re-listen windows. If that recurs when
the user speaks continuously, the **capture** side may also misbehave on the
first turn after idle.

## Tooling built (reuse it — don't rebuild)

On the Pi (`/home/mazhewitt/`):
- `a10-probe.sh` (v3: piper /speak cold vs warm + pw-play + tone, mic recorded)
- `a10-probe-v4.sh` (/say — NOTE: `/say` never speaks, Channel::Say is silent by design)
- `a10-probe-v5.sh` (real `/listen` turn + 50 ms mixer trace)
- `a10-probe-v7.sh` (v5 + **sink-monitor recorder** — the decisive instrument)
- `a10-probe-v8.sh` (silent recorders; waits for a real wake in the journal, auto-stops +25 s)
- `tone.wav` (3 s 1 kHz 48 k), `speech.wav` (canned piper 22.05 k), `weather-q.wav` (corpus utterance)
- Results in `/tmp/a10probe/<ts>/` — **tmpfs-adjacent; lost on reboot**; copy anything precious off.

Key techniques (hard-won):
- Record BOTH `pw-record --target kitchen -P stream.capture.sink=true` (rendered
  output — separates digital loss from analog loss) and `--target kitchen_mic`
  (room truth). Recorder start skew ~0.1–0.2 s — align on a control sound.
- Wall-clock markers (`date +%s.%N`) around every stimulus; wake-latency =
  capture onset delta vs wall delta. Analyzer: `analyze_probe.py` here
  (envelope + Goertzel; AEC on kitchen_mic cancels played audio after ~1.2 s
  convergence — use low thresholds/residuals, and expect near-total
  cancellation while content (radio) is playing: mic analysis is useless then).
- Schedule idle probes Pi-side via `sudo systemd-run --on-calendar=… --unit=a10probe-…`
  so laptop offline doesn't matter.

## Resume protocol (next session — ONE experiment left)

The phone-recording half is DONE (18:57 clip above). The only missing datum is
the **sink monitor** during a real clip: head present in monitor → analog
(XVF DAC or A10); head missing in monitor → digital (inside the PipeWire/XVF
output path). Everything below stands, minus the phone step:

1. Re-arm v8 (`systemd-run --on-calendar=… /home/mazhewitt/a10-probe-v8.sh`)
   after ≥30 min of kitchen silence; extend its stop timeout if retries are
   expected (currently wake+25 s).
2. User speaks ONE continuous "hey jarvis, what's the weather like tomorrow?"
   and reports exactly what was heard (which word audio came in on). If it
   bails, retry immediately — capturing a failing + working turn back to back
   is ideal. **Also have the user record the turn on their phone** (Voice Memos
   .m4a is fine): the `wav-skill` (`.claude/skills/wav-skill/`) was upgraded
   2026-07-09 to measure head-clipping directly — `tts_head_latency` (vs
   span-derived expected latency) and `tts_head_xcorr` (envelope
   cross-correlation against a piper-rendered reference of the expected reply;
   validated to ±30 ms through AAC). The phone mic has no AEC, unlike
   kitchen_mic — it is the better room-truth channel.
3. Read monitor vs mic: head missing in **monitor** → digital (producer /
   satellite playback code); missing only in **mic** → analog (XVF DAC or A10
   input stage) and the timing pins the wake latency.
4. If analog: revisit the A10 (its LinkPlay fw was crash-recovered 2026-07-08
   — behaviour may have changed since; `getShutdown`=0, "sleep: never" set).
   Candidate mitigations: user's idea — **sub-audible warm-up poke at wake**
   (satellite knows the wake moment; prefer low-level noise or ~40 Hz over
   10–15 Hz which HPFs may strip; consider holding the stream open through the
   turn), or a permanent inaudible keep-alive (PipeWire dither). Note: no probe
   has yet caught the amp asleep, so don't ship a mitigation before step 3
   says analog.

## Related

- `../xvf-udev-self-heal-producer-resync/` — 2026-07-08 evening: XVF
  re-enumeration (triggered by an A10 power-cycle, analog-only link — suspected
  ground transient) wedged the engine 3.5 h; that outage is a SEPARATE failure
  mode but overlaps in symptom space. Producer-resync measured; ready to ship.
- `../a10-eq-rearm-after-power-cycle/` — EQ silently off after A10 reboot.
- Memory note: `a10-tts-clipping-investigation` in the agent memory dir mirrors
  this state.
