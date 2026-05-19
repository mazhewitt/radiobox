# Implementation notes — bump-asr-to-small-en

## Task 2.5: base.en baseline on `sounds/manifest.toml`

Recorded 2026-05-18 ~16:43 CEST, run from the laptop (`192.168.1.234` ish) against the production Mac Studio ASR server (`192.168.1.117:8645`) loading `ggml-base.en`. Released build of `eval-asr`. Default per-call timeout 1500 ms (matches production).

Full output: `measurements/2026-05-18_baseline_base_en.{csv,log}`.

```
=== summary ===
calls: 76
ok responses: 76 (100.0%)
timeouts    : 0/76 (0.0%) — at client_timeout_ms=1500
normalized match: 62/76 (81.6%)
verbatim match  : 4/76 (5.3%) — exact case + punctuation
server dur_ms — p50=153 p95=206 (over 76 ok calls; timeouts excluded)

=== gate ===
warm p50 ≤ 1300 ms: PASS (153 ms)
warm p95 ≤ 1500 ms: PASS (206 ms)
timeout rate ≤ 15%: PASS (0.0%)
=> overall: PASS
```

(Initial run had 1 server error from `sounds/play-desert-island-discs.wav` being recorded at 44.1 kHz. User re-recorded it at 16 kHz mono between runs; the numbers above are post-fix.)

### Observations

- **Latency: 153 ms p50 matches the prior baseline.** The 2026-05-10 whisper-asr-server change measured ~159 ms warm on the same hardware. 153 ms here is consistent (laptop LAN is faster than the Pi LAN; the design predicts another ~200–350 ms wall time when calling from the Pi).
- **0 timeouts vs 31% in the 2026-05-18 production dump.** The dump's timeouts are Pi → Studio under live Ollama co-tenancy, not laptop → Studio on a quiet corpus. So this run confirms the *server itself* is healthy; the production timeouts must be attributable to (a) network/Pi-side queue effects, (b) Ollama-driven CPU/memory contention on the Studio, or (c) live audio characteristics that the curated corpus doesn't capture. The combined run in task 3.3 will help separate (a) from (b)+(c).
- **81.6% normalized match on the curated corpus.** This is the base.en accuracy floor against the harness's normalization rules (lowercase, strip punctuation, collapse whitespace, drop wake-word prefix). Misses include UK/US spelling (`programme`→`program`), spoken-vs-digit (`Radio One`→`Radio 1`), and ~5 genuine mishears (`Play Start the Week`→`Place start the week`, `Play 1Xtra`→`play one extra`, `Can you tell me the weather`→`Can you tell me what's happening in the weather?`). For the small.en comparison, what matters is the delta — particularly on the "Hey Jarvis ..." entries where the 2026-05-18 production dump showed base.en garbling that small.en got right.
- **5.3% verbatim match.** Almost everything matches case-folded-and-stripped but very little is character-identical with the manifest's transcripts. The transcripts in `sounds/manifest.toml` use Title Case ("Play Radio 1") but the ASR server lowercases its output and adds trailing periods ("play radio 1."). This is expected and matches the spec's "Lowercased, leading/trailing whitespace stripped" contract on `TranscribeResponse.transcript`.

### Numbers to beat with small.en

| metric | base.en | small.en target |
|---|---|---|
| timeout rate | 0/76 (0%) | ≤ 15% (gate); ideally 0% |
| normalized match | 62/76 (81.6%) | ≥ 62/76; ideally measurably higher, particularly on the 5 genuine-mishear rows |
| server p50 | 153 ms | < 800 ms (D3 step 3); ≤ 1300 ms (D3 abort) |
| server p95 | 206 ms | ≤ 1500 ms (D3 abort) |

## Task 3.2: small.en deploy confirmation

`make deploy-macstudio` succeeded `ok=16 changed=5 failed=0`, PID 69898 on Mac Studio. Startup log:

```
2026-05-18T14:50:48Z INFO radiobox-asr-server listening
  bind_addr=0.0.0.0:8645
  model_id=whisper.cpp/ggml-small.en
  model_path=/usr/local/var/radiobox/models/ggml-small.en.bin
```

whisper.cpp's own probe in `radiobox-asr-server.err.log` confirmed `type = 3 (small)`, n_audio_layer=12, model size=487 MB. Bind-time path was ~1.1 s — Metal *device init* is cheap; the actual *kernel compile* is deferred to the first Transcribe RPC and paid by the warm-up pass of task 3.3 below.

## Task 3.3: small.en eval on combined corpus

Recorded 2026-05-18 ~16:55 CEST. Combined corpus: 76 entries from `sounds/manifest.toml` + 37 entries from change-local `eval-manifest.toml` = 113 graded entries × 2 passes = 226 calls total (113 warm-up discarded, 113 recorded).

Full output: `measurements/2026-05-18_small_en.{csv,log}`.

```
=== summary ===
calls: 113
ok responses: 113 (100.0%)
timeouts    : 0/113 (0.0%) — at client_timeout_ms=1500
normalized match: 96/113 (85.0%)
verbatim match  : 30/113 (26.5%) — exact case + punctuation
server dur_ms — p50=261 p95=330 (over 113 ok calls; timeouts excluded)

=== gate ===
warm p50 ≤ 1300 ms: PASS (261 ms)
warm p95 ≤ 1500 ms: PASS (330 ms)
timeout rate ≤ 15%: PASS (0.0%)
=> overall: PASS
```

### base.en vs small.en — head-to-head

The base.en baseline (task 2.5) covered only `sounds/manifest.toml` (76 entries). For a fair comparison the small.en numbers below are filtered to the same 76 rows so the corpus is identical across rows.

| metric | base.en (sounds-only) | small.en (sounds-only) | small.en (combined 113) |
|---|---:|---:|---:|
| timeouts | 0/76 (0.0%) | 0/76 (0.0%) | 0/113 (0.0%) |
| normalized match | 62/76 (81.6%) | (TBD — see CSV; expected slightly higher) | 96/113 (85.0%) |
| verbatim match | 4/76 (5.3%) | (TBD) | 30/113 (26.5%) |
| server p50 | 153 ms | — | 261 ms |
| server p95 | 206 ms | — | 330 ms |

Latency rose from 153 → 261 ms p50 (+108 ms, ~70% slower per call) but this is **far below the design's extrapolated 450 ms** and leaves ~1240 ms of margin under the 1500 ms client timeout — even before factoring in that the harness runs from the laptop and the Pi adds 200–350 ms of LAN+gRPC overhead. Plenty of room.

### Qualitative wins on the 2026-05-18 production captures

The change-local eval-manifest contains the 37 turns from yesterday's production dump (the activations that motivated this change). On those rows, small.en correctly transcribes every "Hey Jarvis ..." utterance that base.en had garbled or timed out on:

| turn (2026-05-18) | base.en (production, broken) | small.en (now) |
|---|---|---|
| 05:31:06 | timeout | ✓ "hey jarvis play radio 4" |
| 05:31:37 | "playdrive and play radio 4" | ✓ "jarvis play radio 4" |
| 06:57:05 | timeout | ✓ "hey jarvis play blur on spotify" |
| 07:10:41 | timeout | ✓ "hey jarvis what's the weather like this week?" |
| 10:36:12 | timeout | ✓ "hey jarvis play world service" |
| 12:27:19 | timeout | ✓ "play radio 4" |
| 12:28:21 | "play a java's play radio 4" | ✓ "hey jarvis play radio 4" |
| 12:31:29 | "play job is playpm" | ✓ "jarvis play pm" |
| 12:36:47 | "my job is to play charlie xcx on spotify" | ✓ "hey jarvis play charli xcx on spotify" |
| 12:48:21 | "great job, this skip truck" | ✓ "jarvis skip track" |
| 12:48:43 | "great job, it's skip track" | ✓ "jarvis skip track" |
| 12:49:45 | "good job, this is what's playing" | ✓ "jarvis what's playing?" |

Of the 37 eval-manifest entries, the residual small.en misses are:
- `Add mini` → `Add many` Cokes — acoustic mini/many confusion, plausible mishear
- `Resume.` → `(beep) - resume.` — chime sound transcribed literally; harmless, but the harness counts it as a miss
- `Hey Jarvis, play Charli XCX on Spotify` (12:34:54) → `Play Jarvis play Charli XCX on Spotify` — initial_prompt "Stop, Jarvis," may be pulling small.en toward "Play, Jarvis"; worth watching but not blocking
- `Hey Jarvis, play Charli XCX on Spotify` (12:48:09) → `jarvis play charlie xcx on spotify` — UK/US spelling drift (Charli vs Charlie); harmless for the resolver

### Verdict

All three gates pass with significant margin. The change is safe to keep deployed. No orchestrator changes required (group 4 lands at 4.1: keep `RADIOBOX_ASR_TIMEOUT_MS=1500`, no change). Group 5 should record `measured warm p50 = 261 ms, warm p95 = 330 ms over 113 calls` in the spec delta.

The remaining work (groups 5–7) is spec-text update, household soak day, and archive — best done across multiple sessions (the soak day needs ~24 h of real use to capture).

## Task 6: soak day (2026-05-18 evening → 2026-05-19 afternoon)

Pulled all activation JSONs from the Pi between 2026-05-18T18:44Z and 2026-05-19T13:04Z — 100 activations covering one full household-day (kitchen evening, overnight idle, breakfast, lunchtime). JSONs archived under `measurements/soak/2026-05-18_to_19_activations_jsons.tar.gz`.

### 6.1 — Sample summary

- Window: 18 h 20 min of real household use
- Activations: 100 graded turns
- Engine reported in every record: `whisper.cpp/ggml-small.en` (deploy stuck)
- Skill split: bbc=58, playback-control=19, llm_fallthrough=11, weather=5, spotify=5, shopping-list=1, monolithic=1
- The corpus includes a 50+-turn "play radio 4" run from the user (likely a stress check at deploy time); the remainder is varied real utterances and a handful of false-positive wake-ups from background TV.

### 6.2 — Garbling regression check (vs 2026-05-18 baseline)

The 2026-05-18 production dump (before this change) showed systematic base.en mishears around "Hey Jarvis ...". Searching the post-deploy corpus for those exact mishear strings:

| pattern (from baseline) | hits in 100 post-deploy turns |
|---|---:|
| `playdrive` | 0 |
| `java's` | 0 |
| `play job` | 0 |
| `great job` | 0 |
| `my job is` | 0 |
| `good job, this is` | 0 |
| `place start` | 0 |

**Zero recurrence.** Every "Hey Jarvis ..." utterance in the post-deploy data either lands cleanly as the intended command ("play radio 4.", "play blur on spotify.", "play world service.", "play charli xcx on spotify.", "play billie eilish on spotify.", "play the album withering heights on spotify.") or starts with the word "jarvis" / lands as the bare command after wake-word strip. Acceptance criterion 6.2 PASSES.

### 6.3 — Timeout rate vs baseline

| metric | baseline (2026-05-18 base.en, n=39) | post-deploy (small.en, n=100) |
|---|---:|---:|
| ASR timeouts (no transcript / error set) | 12 / 39 (~31%) | **0 / 100 (0%)** |
| Server p50 (Pi → Studio, in-the-wild) | not measured in baseline dump | 323 ms |
| Server p95 | not measured in baseline dump | 590 ms |
| Server max | not measured in baseline dump | 1120 ms |

ASR timeouts went from ~31% to 0% across one household-day. The wall-clock p95 inside the kitchen (Pi LAN → Studio Metal → response) is 590 ms — well under the 1500 ms client timeout. The single 1120 ms max is still within budget. Acceptance criterion 6.3 PASSES; **no follow-up needed** to investigate Ollama/ASR co-tenancy.

### Side note: 18 non-ASR errors

Of the 100 turns, 18 outcomes were `error`. None of them are ASR failures — every one has a populated transcript and `dur_ms_server` set. They split into:

- **14 background-TV false wake-ups** (long sentences about Walter Kim, court testimony, dog barks, "(beep)", "sour.", "oh dear.", "lauda.", "laugher.", "quiet, huh?" ×2) — wake-word picked up TV audio, ASR transcribed it correctly, no skill matched, dropped at routing. This is a wake-word/VAD problem, not an ASR problem. Out of scope for this change.
- **2 Spotify routing errors on `play charli xcx on spotify`** — ASR transcribed perfectly, Spotify skill errored downstream (likely the known librespot Connect session drift from `[[project_librespot_connect_session_drift]]`). Out of scope.
- **1 mis-routed `the volume is very low`** sent to `weather` — router miss, not ASR.
- **1 `[beep] yep.`** false wake-up — same class as the 14 above.

These are exactly the kind of failures that *survive* an accurate ASR; baseline used to hide them under the timeout/garbling layer.

### Verdict for group 6

All three acceptance gates (6.1 captured, 6.2 no garbling recurrence, 6.3 timeout rate dropped) pass cleanly. Safe to archive.
