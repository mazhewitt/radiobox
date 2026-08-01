# ASR fast-path deadline misses when the Mac Studio reloads gemma — turns fail while the transcript arrives 0.4 s late

Status: ready-for-agent (triaged 2026-08-01 — decision recorded below)
Priority: medium
Reported: 2026-07-21
Reporter: mazda (prod — two consecutive failed "play radio 4" turns, diagnosed same evening)

## Symptom

Two consecutive voice turns failed with the spoken ASR-unavailable error
(HTTP 500 `ASR unavailable: ASR server returned Cancelled: Timeout expired`
from the orchestrator), 16:07:33 and 16:07:42 UTC 2026-07-21 (turns
`f896c5be`, `8b7c3669`). The next turn at 16:10 succeeded; no restart of
anything, self-recovered within ~3 minutes.

## Evidence (Loki + Mac Studio ASR logs, 2026-07-21)

- `voice.asr` spans: both turns `ok:false`, `dur_ms≈1502`,
  `timeout_ms=1500`, url `http://192.168.1.117:8645` — the orchestrator's
  fast-path deadline expired.
- ASR server (`co.radiobox.asr-server` LaunchDaemon) was **up and healthy
  throughout**: its 2-minute blank-audio health pings ran ~330 ms before,
  during, and after. It held an established TCP connection from the Pi.
- Turn `8b7c3669`'s transcription **completed successfully 0.4 s after the
  orchestrator gave up**: `transcribe rpc complete turn_id=8b7c3669
  dur_ms=394 transcript="good job, it's play radio 4."` at 16:07:43.09
  (deadline expired 16:07:42.68). Turn `f896c5be`'s request never reached
  compute at all (no rpc log line — cancelled while queued).
- Smoking gun: orchestrator logged `Ollama warmup complete
  model=gemma4:e4b-nvfp4 keep_alive=24h` at 16:08:15 — with the
  orchestrator up since Jul 14 and Ollama up 9 days, this is the periodic
  re-warm, i.e. **gemma was being reloaded into memory on the same Mac
  Studio at exactly that moment**. A multi-GB model load saturates the
  M1 Max GPU/IO; the whisper Metal calls queued behind it just long enough
  to blow the 1.5 s budget. Whisper compute itself stayed ~330–390 ms.

## Mechanism

Shared-host GPU contention: the ASR (whisper, Metal) and Ollama (gemma
nvfp4) share the Mac Studio. During a gemma cold-load/re-warm window
(~40 s), ASR requests stall pre-compute. The orchestrator's fast-path
timeout (1500 ms) has no retry, so every turn inside the window fails
outright — even though the transcript is ready fractionally later.

## Fix directions (pick during triage)

1. **Retry the fast-path once after a deadline miss** — the evidence shows
   the transcript was ready 0.4 s after the first deadline; one retry with
   the same budget would have rescued both observed failures. Cheapest,
   bounded added latency (~1.5 s worst case on a genuinely dead ASR, which
   the existing error path then reports as today).
2. **Raise the 1500 ms fast-path timeout** (e.g. 3 s) — simpler still, but
   pays the extra wait on every genuine ASR outage and slows the
   error-feedback path.
3. **De-conflict the re-warm** — have the orchestrator's periodic Ollama
   warmup (keep_alive=24h refresh) run only when no turn is in flight,
   and/or stagger it to known-quiet hours. Removes the collision cause but
   doesn't help other GPU-contention sources (a long gemma generation from
   a prior turn could in principle do the same).
4. Any combination; 1 + 3 is the belt-and-braces shape.

## Decision (mazda, 2026-08-01)

**Do 1: retry the fast path once on a deadline miss, same 1500 ms budget.**
The evidence rescues both observed failures on one retry, and the added cost
falls only on a genuinely dead ASR (~1.5 s before today's spoken error), not on
every turn. Raising the timeout (option 2) was rejected for the opposite
reason: it taxes every real outage and leaves nothing in the logs marking a
contention event.

Not in scope: 3 (de-conflicting the Ollama re-warm). It removes one collision
source but not the general case — a long gemma generation from a prior turn can
stall whisper the same way — and the retry covers both. Revisit if the retry
proves insufficient.

Implementation note: log the retry distinctly (a WARN with the first-attempt
`dur_ms`) so the frequency question below becomes answerable from Loki without
a separate counting exercise.

Open question, now answerable after the fix lands: how often does this happen? One LogQL
count over the span archive for `voice.asr ok:false` +
`Timeout expired` per day would size the problem before choosing (today's
24h count was exactly these 2).

## Files / pointers

- `crates/radiobox-orchestrator/src/http/listen/asr.rs` (fast-path timeout
  + WARN "ASR fast-path failed")
- Orchestrator Ollama warmup (`server.rs`, "Ollama warmup complete")
- `deploy/ansible/roles/macstudio_asr_server/` (the ASR LaunchDaemon)
- Diagnosis session evidence: Loki `{unit="radiobox-orchestrator.service"}
  |= "voice.asr"` around 2026-07-21T16:07Z; Mac Studio
  `/usr/local/var/log/radiobox-asr-server.out.log`
