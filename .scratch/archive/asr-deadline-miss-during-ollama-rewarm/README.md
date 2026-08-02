# ASR fast-path deadline misses when the Mac Studio reloads gemma — turns fail while the transcript arrives 0.4 s late

Status: done — retry implemented 2026-08-02; the timeout revisit it triggered
was settled by mazda the same day: 3000 ms accepted and consolidated into a
single `group_vars/all.yml` value (it had diverged four ways), so the failure
path is ~6 s by deliberate choice. Only the frequency measurement remains, and
it now answers itself from the retry's own logs. See Comments.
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

## Comments

**2026-08-02 (scratch-loop):** Implemented. `transcribe_with_retry` in
`crates/radiobox-orchestrator/src/http/listen/asr.rs` issues exactly one extra
`transcribe` RPC on a deadline miss, same budget, capped at two attempts.
Logs `event = "asr.fast_path_retry"` with `first_attempt_ms` + `timeout_ms`,
and stamps `retried` / `retry_first_attempt_ms` on the `voice.asr` span — so
the "how often does this happen?" question is now answerable straight from
Loki, as the decision's implementation note asked.

Also `pub use tonic::Code;` in `crates/radiobox-asr-client/src/lib.rs`:
`AsrClientError::ServerError`'s `code` field was previously unmatchable by any
consumer that doesn't itself depend on tonic, which the orchestrator
deliberately does not (dev-dep only).

### Scope correction: a deadline miss wears TWO faces, and the issue's own incident wore the other one

Implemented first as retry-on-`AsrClientError::Timeout` only. That was wrong,
and it would have shipped a green-but-inert fix. The error quoted at the top of
this issue —

> `ASR unavailable: ASR server returned Cancelled: Timeout expired`

— is the `Display` of `AsrClientError::ServerError { code: Cancelled }`, NOT
`AsrClientError::Timeout`. `map_status`
(`crates/radiobox-asr-client/src/lib.rs:206-218`) maps only `DeadlineExceeded`
to `Timeout`; everything else non-`Unavailable` becomes `ServerError`.

The mechanism: `AsrClient::transcribe` bounds the call with a local
`tokio::time::timeout` AND sends a `grpc-timeout` header of the *same*
duration, so one physical deadline miss races two enforcers — the client's
timer (`Timeout`) against tonic's server-side enforcement, which always answers
`Status::cancelled("Timeout expired")`. Verified against tonic 0.12.3's source.
`is_deadline_miss` therefore matches both. Deliberately still NOT retried:
`Unavailable`, non-`Cancelled` `ServerError`, `InvalidResponse`.

TDD: red → green twice. The `Cancelled` test got 1 RPC before the widening and
2 after. Tests drive a real `AsrClient` against a real in-process tonic server.
8/8 in the module; `make test-local` exit 0. A critic independently reverted
the predicate and confirmed the `Cancelled` tests fail without it.

### FLAGGED FOR A HUMAN DECISION: this issue's latency arithmetic is stale

The decision above says "same 1500 ms budget" and prices the retry at
"~1.5 s worst case on a genuinely dead ASR". **Prod has not been at 1500 ms
since 2026-07-26.** `deploy/ansible/inventory/group_vars/pi.yml:111` is
`radiobox_asr_timeout_ms: "3000"`, bumped for an unrelated reason (whisper
medium.en server compute doubled to 620-810 ms after the 2026-07-25 ASR
redeploy). Only `laptop_vms.yml:65` is still 1500.

So on the Pi this change makes the failure path **3 s → 6 s**, not 1.5 s → 3 s.
Nothing breaks — the satellite's `RADIOBOX_WAKE_TIMEOUT_S` is 30 s — but the
tradeoff that was actually approved is off by 2x for the box that matters, and
6 s of silence before "Sorry, I couldn't hear you" is a long time in a kitchen.

`pi.yml:109-110` anticipated exactly this and asked for the revisit **by
name**: *"revisit when the compute regression is diagnosed or the retry-once
fast-path lands."* The retry-once fast-path has now landed. The options are to
lower the Pi back toward 1500-2000 ms now that a retry covers the tail, or to
accept 6 s. The loop deliberately did not choose — it is a prod tuning call.

### Critic findings dismissed on the record

- **No OpenSpec spec delta.** `openspec/specs/speech-understanding/spec.md:333-348`
  describes the fallback behaviour "when the gRPC Transcribe call fails". Both
  scenarios stay true: a retry that also fails still fails, and serves the same
  outcome. Treated as a bug fix, not a capability change. One real residual
  noted rather than fixed: on a retried turn the `voice.asr` span's `dur_ms`
  now covers up to two round trips, so `scripts/latency-waterfall.py` will show
  unexplained p95 outliers unless the reader checks the new `retried` attr.
  Worth a line in `latency-observability` next time it is deltaed.
- **The `Timeout` half is tested via a path prod may never take.** True and now
  documented in the `is_deadline_miss` doc comment rather than papered over:
  the stub returns an explicit `DeadlineExceeded`, but `radiobox-asr-server`
  sets no server-side timeout, so in prod `Timeout` arises only from the
  client-local timer. Faithfully simulating that means sleeping past the
  deadline, which reintroduces the very client/server race that made an earlier
  version of these tests flaky. The `Cancelled` half — the one the real
  incident wore — is exercised exactly as prod produces it.

### Follow-ups surfaced, not actioned

- `is_deadline_miss` treating `Cancelled` as a deadline is an unpinned
  invariant about `radiobox-asr-server`: if that server ever gains
  `Server::builder().timeout(..)`, unrelated timeouts would be swept into the
  retry. Documented in the doc comment; nothing enforces it.
- The whisper medium.en compute regression that forced the 1500→3000 bump
  ("initial-prompt biasing is the prime suspect") has no `.scratch/` issue of
  its own — it is only referenced parenthetically from `pi.yml` and from here,
  despite being the actual reason prod sits at 3000 ms.

**2026-08-02 (mazda) — timeout settled at 3000 ms, single configuration.**
The flagged question above is closed: 3000 ms stands, and the ~6 s worst-case
failure path is accepted.

The value had diverged **four ways**, which is why the decision above could be
written against a 1500 ms budget that no deployed host had used for a week:

| layer | was | now |
|---|---|---|
| `crates/radiobox-orchestrator/src/config.rs` fallback | 500 | 3000 |
| `roles/env_rendering/templates/orchestrator.env.j2` default | 500 | 3000 |
| `group_vars/laptop_vms.yml` | 1500 | *(removed)* |
| `group_vars/pi.yml` | 3000 | *(removed)* |
| `group_vars/all.yml` | *(absent)* | **3000 — single source of truth** |

Both per-group overrides are gone and replaced by pointer comments, so the next
person to change this changes it once. Verified empirically with
`ansible-inventory --host`: radiobox-pi and radiobox-vm both resolve `"3000"`.

Two things that fixes beyond tidiness:

- The dev VM ran a **tighter** deadline (1500 ms) than prod (3000 ms), so it
  could not reproduce prod's timing behaviour — the opposite of what a dev
  mirror is for.
- The Rust and Jinja fallbacks both read **500 ms**, a value every real turn
  now blows. Any host that lost the env var would have failed 100% of turns
  while looking configured.

`error_kind` was also added to the `voice.asr` span as a bounded label
(`timeout` / `unavailable` / `server_error` / `invalid_response`) — the
latency-observability spec had required it since before this change but nothing
ever emitted it. A server-side `Cancelled` deadline maps to `timeout`, not
`server_error`, so the "how often do we miss the deadline?" count does not
split across two labels.

The open frequency question at the top of this issue is now self-answering:
count `event="asr.fast_path_retry"`, or `voice.asr` spans carrying
`attrs.retried`, over whatever window you like.
