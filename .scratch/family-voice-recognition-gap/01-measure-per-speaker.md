# The box understands Maz better than the rest of the family

Status: ready-for-human — all of Plan A (tooling) is on main as of 2026-11-11: A.1 recorder + A.4 script card, A.2 replay harness, A.3 near-miss logging. What remains is yours: the Pi deploy for A.3 (then a first `wake.near_miss` line in Loki) and the recording sessions in section B. The two "escalated" entries below were a flaky test, not the work (see the 2026-11-11 comment) — was: ready-for-agent (build the tooling); recording sessions are ready-for-human
Reported: 2026-11-01
Reporter: mazda (from the family)

## Description

The female members of the family say Radiobox doesn't understand them, and it
does seem to work better for Maz. A first look at the prod clips
(2026-11-01, on the Studio) supports this. It also shows the biggest measurable
loss is the **wake verifier**, not speech-to-text.

There are no speaker labels, so median voice pitch (autocorrelation F0 per
clip) is the stand-in, split at 185 Hz. That hasn't been checked by ear yet.
Children may be among the higher voices.

### Finding 1: the verifier rejects their real wakes about 8× as often

Between 2026-10-02 (verifier enforced at 0.62) and 2026-11-01, Loki shows 127
`wake rejected by verifier` lines. 124 matched a local clip by confidence and
time (the Pi logs in UTC; filenames carry confidence to 4 dp). Of those, 6 have
a wake phrase in the nightly whisper-large transcript. The rest are correct
rejections.

| Voice | Real wakes accepted | Real wakes rejected | Loss |
|---|---|---|---|
| Lower (<185 Hz) | 163 | 2 | 1.2% |
| Higher (≥185 Hz) | 36 | 4 | 10% |

Fisher's exact test: p = 0.014. The 1.2% true-wake loss measured when the
verifier was validated ([[verifier-experiment-1-result]]) holds for Maz's
voice only. The training corpus was mostly Maz.

The four lost wakes (all under `/usr/local/var/radiobox/turn-audit/clips/`):
- `20261005T101135` (340 Hz)
- `20261022T221527` (372 Hz)
- `20261022T221734` (390 Hz)
- `20261024T154036` (258 Hz)

### Finding 2: speech-to-text is worse for them, but less clearly

These are the 177 hand-labelled clips from `.scratch/asr-prod-corpus-eval/`
(the eval data is in `/usr/local/var/radiobox/turn-audit/asr-eval/`). The
figures are command-correct after the wake strip.

| Config | <185 Hz (n=148) | ≥185 Hz (n=29) |
|---|---|---|
| medium.en + word list (prod until the bump) | 48% | 41% |
| medium.en + sentence prompt | 68% | 52% |
| large-v3 + sentence4 (being deployed) | 76% | 59% |

The large-v3 gap is p = 0.07 (Fisher). Some of the ≥185 Hz misses are
background speech or scoring nits. The real ones:
- "oat milk" heard as "oatmeal"
- "ajvar" heard as "ivar"
- "jarvis stop" heard as "stop it, stop it, stop"
- "hey jarvis stop" heard as "hey jarvis.", which looks like the end of speech
  detected too early (`satellite-post-wake-endpointing`), not whisper

### Finding 3: the biggest gap may not be in the data

Only 18% of accepted wakes are higher voices. Either they use the box less, or
the openWakeWord detector never fires for them. A wake that doesn't fire leaves
no span and no clip, so no log can measure it. That is what the recording
session below is for.

## Plan

### A. Tooling (ready-for-agent)

1. **`make record-voice-session`**. This records raw XVF3800 audio on the Pi
   for N minutes, labelled, and pulls the WAV back to the Studio under
   `/usr/local/var/radiobox/voice-sessions/<date>-<label>/`.
   - Open question: can `arecord` open the capture device while the wakeword
     container's PipeWire holds it? If it can't, stop
     `radiobox-wakeword.service` for the recording and restart it in a trap,
     so it comes back even on Ctrl-C.
   - Reuse `deploy/scripts/xvf_aec_measure.sh record` where possible.
   - Capture what the detector hears (the same channel and processing), or
     the replay won't be faithful. Check against the wake-loop input path.
   - Mind [[pi-pipewire-xvf-reenumeration-spinloop]]: don't start a second
     PipeWire.
2. **Replay harness.** This runs a session WAV through the prod pipeline
   offline:
   - the streaming openWakeWord detector, with the detector VAD at 0.5 as in
     prod;
   - the verifier;
   - the 600 ms ASR preroll;
   - large-v3 + `deploy/asr-vocabulary.txt`, scored with `asr_eval_score`.

   It reports per speaker: utterances, detector fired, verifier accepted,
   command right. It also sweeps the detector and verifier thresholds, so a
   threshold change can be judged without re-recording. Segment speakers with
   the spoken "This is <name>" markers, or a cue sheet with timestamps.
   Reuse whatever the wake knob sweep used to replay ([[wake-knob-sweep-result]]).
3. **Near-miss logging** (separate small change). Log detector peaks between
   about 0.2 and the fire threshold (rate-limited), so failed wake attempts
   show up in day-to-day Loki data, not only in sessions.
4. **Printable script card** for each person, in the scratch folder. It lists
   the lines and the positions (below).

### B. Recording sessions (ready-for-human)

Every family member who's willing, Maz included as the baseline.

- **Round 1: raw recording, about 10 minutes.** The box is deaf. Each person
  starts with "This is <name>", then reads about 20 lines:
  - some from where they usually stand;
  - some from across the room;
  - a few with music at normal volume.
- **Round 2: live, about 5 minutes.** The box is listening. Each person talks
  to it normally and keeps a tally of tries and of times it responded. This
  catches end-of-speech, beep and repetition effects that a replay misses.

Lines: their own real commands plus a shared set everyone says, so speakers
can be compared on the same words:
- "Hey Jarvis, put oat milk on the shopping list"
- "Hey Jarvis, stop"
- "Hey Jarvis, play Radio 4"
- "Hey Jarvis, what's the weather like?"
- "Hey Jarvis, pause"

The audio stays on the Studio (family voices: never an artifact, never
published). The NAS training set can take a copy once labelled.

### C. Likely fixes, once measured

- **Verifier.** Retrain with their real wakes (session audio plus the 4 lost
  clips) properly represented, possibly reweighted by speaker. A lower
  threshold is the stopgap: the cost is the share of about 120 rejections a
  month of false fires that would get through. The session sweep gives the
  exact trade-off.
- **Detector.** If Round 1 shows misses before the verifier, look at the
  openWakeWord threshold and VAD for their voices, or a custom
  `hey_jarvis` model trained with their samples.
- **ASR.** large-v3 is already the step up. Re-measure on session audio before
  doing anything further.
- **Endpointing.** Feed early cut-offs into `satellite-post-wake-endpointing`.

## Reproducing the first look

The scripts are throwaway (session scratchpad), but the method is simple:
- **F0:** numpy autocorrelation over 40 ms frames, keeping the top 40% of
  frames by energy with a peak above 0.6, lag range 70–400 Hz; take the
  median.
- **Rejections:** a Loki query on `{host=~".+"} |= "wake rejected by
  verifier"`, matched to clip filenames by confidence (±0.0006) and time
  (±10 s).
- **Wake phrase:** a regex over `transcripts-cache.json`.

## 2026-11-01 evening: 11 wakes, all Maz's wife (speaker confirmed by Maz)

Clips are in `/usr/local/var/radiobox/turn-audit/voice-sessions/2026-11-01-wife-recent/`.
Pitch 216–330 Hz, except one at 143 Hz ("thank you." on near-silence; probably
not her). Of 10 real attempts, **5 worked**:

- worked: Mr Green ×2, cardboard and paper collection, weather. The weather one
  got a place name wrong: heard as "kuzmat", unconfirmed.
- **verifier rejected 2**: 18:58 "hey jarvis, play the music" (score 0.002) and
  19:23:11 "hey jarvis!" (0.574, just under 0.62).
- **window 1 bailed while she was still talking, 3**: 19:23:18, 19:28:38 and
  19:28:50. In each, the 500 ms after the fire is at 50–67 dB with her speech
  in it ("…what's the"), yet `vad_speech_ms=0` and `vad_no_speech_bailed=true`.
  The late boop then plays over her, she stops, and the second window gets
  nothing, or noise that becomes the teaching reply.

### Finding 4: window-1 bails over speech, far more for higher voices

Across 1,132 prod `wake.capture` spans with a local clip (2026-07-24 to
2026-10-31), the energy in the first 500 ms after the fire is the clip from
2.0 to 2.5 s. 50 ms frames over 45 dB count as loud.

| Voice | n | window 1 bailed | bailed with ≥200 ms loud |
|---|---|---|---|
| <185 Hz | 782 | 22% | 6% |
| ≥185 Hz | 350 | 46% | 20% |

This includes false wakes and TV (media can be loud), so it's an upper bound
on real cut-offs. The gap is still 3×. Suspects:

- `DEFAULT_VAD_NO_SPEECH_MS=500` with `DEFAULT_VAD_MIN_SPEECH_MS=200` leaves
  little slack after a late fire.
- Silero at 0.5 may score her far-field voice lower.
- The VAD's state resets at window start.

Replaying these clips through the satellite's VAD offline would show which.
This is likely the cheapest win in the issue, and possibly bigger than the
verifier.

### Finding 4, continued: offline VAD replay

The replay uses the satellite's own `pysilero_vad` and the same 600 ms
`prime_vad_with_preroll` priming. It reproduces prod's window-1 bail decision
on 94% of 1,036 clips. The scripts are throwaway (session scratchpad):
`vadsim.py` / `vadknobs16.py`.

Window-1 bail rate in the replay, first 500 ms only, because bailed clips end
there. "Command" means the whisper-large transcript of the clip has ≥2 words
after "jarvis".

| Clips | prod (0.5, 200 ms) | thr 0.35 | min 128 ms | thr 0.35 + min 128 ms |
|---|---|---|---|---|
| real command, <185 Hz (n=429) | 2% | 1% | 1% | 0% |
| real command, ≥185 Hz (n=79) | **13%** | 9% | 11% | **5%** |
| no wake phrase (false), <185 (n=212) | 67% | 63% | 62% | 56% |
| no wake phrase (false), ≥185 (n=186) | 72% | 65% | 66% | 59% |

- Her far-field speech scores 0.2–0.6 on silero, where Maz's sits at 0.85+.
  At a 0.5 threshold with 7 consecutive chunks needed inside 16, she often
  never qualifies.
- Priming made her 3 cut-off clips score *lower* than a cold VAD would have.
  The aggregate doesn't show that (cold bails slightly more overall), so
  priming is not the general cause.
- Cost of `thr 0.35 + min 128 ms`: about 11 points fewer false wakes bail in
  window 1. That matters less now that the verifier rejects most false wakes
  before capture.
- Lowering `vad_threshold` globally would also move the end-of-speech tail
  (silence = prob < thr), so captures would run on into background audio.
  The fix should be a **window-1 onset threshold and min-speech** that are
  separate from the tail threshold.
- Next: TDD the separate window-1 onset knobs, then check on the VM, then
  ask her.

## Comments

### 2026-11-10 (scratch-loop, opus-implementer + adversarial-critic)

Near-miss logging (Plan A item 3) is built. The satellite finds near-miss episodes: a run of detector scores at or above the floor that never reaches the fire threshold. Each emits one `wake.near_miss` radiobox.span/v1 span with `wake_confidence` (episode peak, 4 dp) and `fire_threshold`, turn_id "", from `_NearMissTracker` in detect_loop.run_loop. Rate limit counts detector frames (default 30 s). No clip, verifier call, cue, capture or dispatch, so the fire path is unchanged. Knobs: RADIOBOX_WAKE_NEAR_MISS_FLOOR (0.2, 0 = off) and RADIOBOX_WAKE_NEAR_MISS_INTERVAL_S (30), wired via config.py, group_vars/all.yml, wakeword.env.j2, with a deploy test matching code defaults.

Retry fixed two critic findings: removed the unobservable floor<=0 branch and rewrote test_floor_zero_disables (three runs, interval 0, control at floor 0.01; fails under >= to > mutation); added openspec change `wake-near-miss-logging` (ADDED wake-word-loop requirement, MODIFIED latency-observability Span schema v1 allowing turn_id "" on named turn-less spans), passes `openspec validate --strict`.

Tests: satellite/tests/test_wakeword_near_miss.py (9), deploy/_lib/tests/test_satellite_defaults.py::WakeNearMissDeployTests (2), tools/turn_audit/tests/test_turns.py::test_turnless_near_miss_span_is_neither_a_turn_nor_an_orphan. Mutation: 11 mutations in the diff, all red. Gate: make test-local exit 0.

Not done (human): make test-all, Pi deploy, live check in Loki (tasks 2.1-2.4 in the change).

### 2026-11-10 (scratch-loop escalation: record_voice_session.sh, two attempts failed)

Plan A item 1 (deploy/scripts/record_voice_session.sh + test + Makefile target + test-all.sh hook) was reverted. The script-card.md was left in place (docs only).

Attempt 1 failed the critic with these confirmed major findings:
- Second Ctrl-C during restart leaves the box deaf: restart_wakeword did `trap - EXIT INT TERM` (SIGINT back to default) before the foreground ssh, so a repeated Ctrl-C killed the ssh and bash, and the WARNING never printed. Fix: `trap '' INT TERM` (ignored signals survive exec); test with a second INT sent from inside the `systemctl start` stub.
- Exit 124 treated as success with no check that audio was captured; the scp stub wrote a 0-byte WAV and the test passed on it. Fix: refuse a WAV under ~1 s of 16 kHz stereo s16 (64 KB + 44 B) with "no audio captured - is kitchen_mic present?"; stub writes a realistic size by default, plus a header-only failure case.
- `set -uo pipefail` without -e breaks the shell strict-mode Hard rule. Fix: `set -euo pipefail`, with `rc=0; ssh ... || rc=$?`.
- ssh/scp after the probe had no timeout (stop, record, podman cp, scp, and both trap calls). Fix: one `SSH_OPTS=(-o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=4 -o BatchMode=yes)` on every ssh/scp.
- Default root /usr/local/var/radiobox/voice-sessions is root-owned on the Studio, so `make record-voice-session` could never succeed with defaults. Fix: default to /usr/local/var/radiobox/turn-audit/voice-sessions (existing, user-writable precedent), and prove the default path with an empty RADIOBOX_VOICE_SESSIONS_DIR.
- Exit 0 even when wakeword fails to restart (trap never calls exit). Fix: `exit 1` in the trap when `systemctl start` fails; add a stub mode where start fails and assert rc != 0.

Attempt 2 failed the gate: make test-local was RED (exit 2), cause in code outside this item's files:
`a10_gate::tests::spawned_nudge_logs_the_callers_turn_id` panicked at crates/radiobox-orchestrator/src/a10_gate.rs:340:9 (1630 passed; 1 failed). This is from the 08a70f1c A10 nudge commit and is likely a flaky or order-dependent test; investigate separately before retrying.

### 2026-11-10 (scratch-loop escalation: voice_session_replay.py, two attempts failed)

The replay tool (tools/turn_audit/src/voice_session_replay.py, its test, and the pyproject.toml entry) was reverted; script-card.md also dropped from the working copy (untracked-added by the loop).

Attempt 1 failed the critic with these confirmed major findings:
- The reason for omitting the window-1 onset gate was factually wrong. vad_capture.vad_endpointed_capture(frames_iter, vad, ...) takes any iterator, and preroll_tail_has_speech, prime_vad_with_preroll and window1_min_speech_ms (wake_turn.py:161-190) are public, so window 1 can be replayed offline (3f56a53d did exactly that on 1,036 clips). Fix: Option A, import them, add a per-speaker "window 1 survived" column between "verifier accepted" and "command right", and end the ASR slice at window 1's capture. Option B, state the true reason (parameter selection in wake_turn.handle_wake_turn is not reusable without copying).
- An ASR timeout or gRPC error became an empty transcript and was counted as a "command right" miss: eval_asr writes failures as actual='' with the message in the `error` column and rc stays 0/1. Fix: raise (or count a separate asr_error) when rows[0]['error'] is non-empty; add a stub-transcriber test.
- The eval-asr subprocess.run had no timeout= (Hard rule). Fix: timeout derived from timeout_ms plus margin for warm-up; on TimeoutExpired raise RuntimeError with the stderr tail.
- The render test ran with no sweep, so the sweep table branch was unobserved. Fix: build the report with detector_sweep and verifier_sweep and assert a specific row such as '| 0.5 | 0.6 | 2/1 | 1/0 |'.

Attempt 1 also hit make test-local RED (exit 2): a10_gate::tests::spawned_nudge_logs_the_callers_turn_id panicked at crates/radiobox-orchestrator/src/a10_gate.rs:340:9 (assert out.contains("warmup.a10_nudge result=skipped"); 1630 passed, 1 failed).

Attempt 2 fixed nothing the gate cared about: make test-local RED again (exit 2) with the same test failing at a10_gate.rs:340:9 (1630 passed; 1 failed; 7 ignored). The cause is in code outside this item's files, from the 08a70f1c A10 nudge commit, likely flaky or order-dependent. Investigate and fix that test separately before retrying this item.

### 2026-11-11 (main session: the two escalations above were recovered and landed)

Both escalations were caused by one flaky test, not by the work. `a10_gate::tests::spawned_nudge_logs_the_callers_turn_id`
(landed by the loop's own `wake-warmup-boop-race/04` commit) failed 2 of 6 full orchestrator lib runs, so every later
gate could go red. It now runs in its own test binary (`tests/a10_gate_nudge_turn_id.rs`): 12 of 12 green.

In both items the second attempt had already fixed every confirmed finding; the critic's resolution check marked all six
(recorder) and all four (replay harness) as fixed. The reverted files were restored from the jj snapshots taken just
before the revert (`2213f157` and `acffb303`) and re-verified on 2026-11-11:
- `make test-local` exit 0 with both in the tree (recorder tests 19/19, turn_audit 196 passed).
- Recorder mutation checks, each red then restored byte-identical: scp without the ssh options, default root changed,
  no stop before recording, EXIT trap removed. The critic had already checked the second-Ctrl-C, failed-restart and
  empty-WAV cases the same way.
- Replay harness: the implementer's six mutants (onset threshold off, onset min speech 200 ms, ASR error column
  ignored, ASR slice back to the cue end, sweep cells swapped, timeout removed) each killed by its test.
- The recorder was run against the dev VM only (10 s, default output root): 2 ch, 16 kHz, s16, 640,272 bytes, and
  `radiobox-wakeword.service` active again afterwards. It has never been run against the Pi.

**Plan A.1's output path changed.** The plan says `/usr/local/var/radiobox/voice-sessions/`; that directory's parent is
root-owned on the Studio, so the default is now `/usr/local/var/radiobox/turn-audit/voice-sessions/<date>-<label>/`,
beside the 2026-11-01 clips. `RADIOBOX_VOICE_SESSIONS_DIR` overrides it.

How to run a session (Round 1, from the Studio):

    make record-voice-session LABEL=<name> MINUTES=10

- It stops `radiobox-wakeword.service` on the Pi, so the box is deaf for the whole recording, and restarts it on
  success, on failure and on Ctrl-C. If the restart itself fails it says so and exits non-zero.
- It records `kitchen_mic` through the existing PipeWire container (16 kHz, 2 channels; channel L is what the detector
  scores) and refuses a recording with under about 1 s of audio.
- Known limit: Ctrl-C during the recording restarts wakeword at once, but the recorder on the Pi keeps running until
  its time is up (harmless; its file is already removed).
- The printable card is `script-card.md` in this folder.

How to replay a session (needs an ASR server with large-v3 and the prod prompt, and a cue sheet
`start_s,end_s,speaker,expected`):

    cd tools/turn_audit && uv run radiobox-voice-replay --wav <session.wav> --cues <cues.csv> \
        --server <asr-server-url> --verifier <weights.npz> \
        --detector-sweep 0.5,0.6,0.72 --verifier-sweep 0.4,0.5,0.62

It reports per speaker: utterances, detector fired, verifier accepted, window 1 survived, command right, plus ASR
errors as their own column. Not replayed: prod's late-boop second window, and the detector is not reset after a fire.
The harness has not yet been run on real session audio, because no session exists.

**2026-11-24 — a live verifier reject of a real wake.** Pi, 2026-11-23 19:02:13 UTC,
clip `20261123T190213Z_9c5f0426…_c0.9096.wav`: detector 0.910, `verifier_score` 0.595
against the 0.62 threshold, rejected, with Spotify playing. Whisper large-v3 hears
"Hi Jarvis." in the clip, and the same voice woke the box 2.6 s later (verifier 0.974).
The speaker has not been identified. One data point for the verifier retrain.
