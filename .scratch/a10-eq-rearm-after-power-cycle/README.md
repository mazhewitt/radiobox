# A10 EQ stays off after an A10 power-cycle until the content profile changes

Status: ready-for-human (signal landed 2026-09-20; live proof owed: power the A10 off, play 3×, `curl :8080/health | jq .a10` → reachable:false + ONE journal WARN; power on, play once → reachable:true; then close) — decided 2026-09-20: BUILD the "A10 unreachable for N consecutive plays" signal, as a throttled WARN **plus** an `a10` reachability block in `/health` (a log-only WARN was already there in July and nobody saw it). Test surface: wiremock in `crates/radiobox-orchestrator/src/eq.rs` tests + the `/health` JSON test. Everything else shipped 2026-07-21 (`openspec/changes/archive/2026-07-21-eq-reapply-on-every-play/`).
Reported: 2026-07-08
Reporter: agent (found during the audio wake-clipping diagnosis)

## Problem

The A10 ships EQ globally OFF after every power-cycle/reboot. The orchestrator
re-arms it (`EQOn` + `EQLoad:<preset>`) — but only when `needs_apply` says the
content profile *changed* (`crates/radiobox-orchestrator/src/eq.rs:136`,
`last != Some(next)`). The comment on `apply_eq` claims "`EQOn` is re-sent
every change so the EQ re-arms after an A10 power-cycle", but after a
power-cycle the orchestrator's cached `last` profile is unchanged, so if the
user keeps listening to the same content class (e.g. speech → speech), the
dedupe skips the send entirely and the speaker plays flat indefinitely.

Observed live 2026-07-08: after the user rebooted the A10 (LinkPlay module had
crashed), `EQGetStat` showed EQ off; manual `EQOn`+`EQLoad:Spoken Word`
restored it.

Related, observed the same evening: the A10's network module had been dead for
an unknown period (no ping, EQ calls failing with "A10 unreachable" WARNs) and
nothing surfaced — best-effort by design, but a persistent-unreachable
counter/health note would have caught it.

## Fix sketch (TDD)

- Either re-send `EQOn`+`EQLoad` unconditionally on every play (cheap, 2 GETs,
  already best-effort + deduped only per-play), or add a TTL / probe:
  `EQGetStat`-style verification is unreliable (returns `{"status":"Failed"}`
  even when EQ is on — use the `EQLoad` response's `EQStat` field instead).
- Simplest robust option: drop the dedupe (`needs_apply`) and always apply on
  play; keep the existing wiremock tests, update the dedupe test to assert the
  new behaviour.
- Optional: WARN-throttled "A10 unreachable for N consecutive plays" signal.

## Comments

**2026-07-21 (scratch-loop iteration 1):** Implemented per the recorded
decision — dropped `needs_apply` and the `last_eq_profile` cache entirely;
`apply_eq` now runs unconditionally on every play (zone gate is the only
suppressor). Implementer: qwen-implementer (local), with a hand-finished
`server.rs` edit after a qwen timeout. TDD evidence: new regression test
`tests/a10_eq_reapply_after_power_cycle.rs::a10_eq_is_reapplied_on_every_play_even_when_profile_is_unchanged`
failed red (2nd same-profile play suppressed, got 2 requests not 4), green
after the fix. `cargo test -p radiobox-orchestrator` 1035 passed / 0 failed;
`make test-local` green. Critic review addressed: stale dedupe comments in
`eq.rs`/`server.rs`/test fixed; `content-aware-eq` spec updated via change
`2026-07-21-eq-reapply-on-every-play` (dedupe requirement replaced with
apply-on-every-play + power-cycle re-arm scenario).

Still open (deliberately deferred):
- Optional WARN-throttled "A10 unreachable for N consecutive plays" signal.
- Critic noted a pre-existing test gap: no test asserts zero EQ calls when
  the active zone is living_room (spec scenario exists, unverified).

- 2026-09-20 (Maz, via Claude): **decision — build it, `/health` + WARN.** Rationale:
  the July outage already emitted per-call "A10 unreachable" WARNs and nothing
  surfaced, so a log-only signal repeats that failure. Scope for the agent:
  1. `eq.rs`: count consecutive failed EQ applies (reset on success); at N
     (default 3, env-overridable e.g. `RADIOBOX_A10_UNREACHABLE_PLAYS`) emit
     ONE `WARN a10 unreachable for N consecutive plays`, then stay quiet until
     a success resets it.
  2. `/health`: add `"a10": {"reachable": bool, "consecutive_failures": u32,
     "last_ok_at": ts|null, "last_error": str|null}`, driven by the same counter.
     `reachable` = false once the threshold is hit. Never affects overall status
     (best-effort device).
  3. Tests: wiremock — N failures → one WARN + `/health.a10.reachable=false`;
     N+1 failures → still one WARN; a success → reset + `reachable=true`.
     Also close the critic's noted gap: zero EQ calls when the zone is
     living_room.
  4. `health-check.sh` prints the block (follow `inference-liveness-probes/02`'s
     pattern once it lands; not a blocker).

- 2026-09-20 (scratch-loop, opus-implementer + critic): **signal landed.** `eq.rs`:
  `EqConfig.unreachable_plays` (`RADIOBOX_A10_UNREACHABLE_PLAYS`, default 3,
  clamped ≥1 — **intentionally env-only**, not templated in
  `orchestrator.env.j2`, same as `RADIOBOX_A10_EQ_TIMEOUT_MS`; the default
  covers the use case), `apply_eq_result` (real impl; `apply_eq -> bool` is a
  wrapper so callers are untouched), `A10State` + `A10Health`,
  `apply_eq_recording` (inactive config / living-room skip never record; one
  WARN at the threshold, debug after, INFO "reachable again" on the success
  that ends a marked outage; per-attempt warns kept). `server.rs`
  `ServerState.a10_state`, `HealthResponse.a10`; `status.rs` snapshot (no I/O).
  `health-check.sh`: `a10_reachable` in detail + " (A10 unreachable: <err>)" on
  the message, status unchanged. Tests: `tests/a10_reachability_health.rs` (3,
  incl. the critic's living-room gap driven through a REAL resolver zone stub
  with `dry_run=false`, and the WARN throttle asserted via a tracing capture
  layer scoped by the mock's host:port) + `eq::tests::inactive_config_never_
  records_a_failure` + `deploy/_lib/tests/test_a10_health_surfaces.py` (3).
  RED first; mutation (reset-on-success deleted) RED; `cargo test -p
  radiobox-orchestrator` EXIT=0 (1646 passed). Critic: ship; race safety
  verified (warned flag set inside the same write-lock as the increment).
  Spec: ADDED requirement in `openspec/changes/a10-reachability-signal/`
  (validate ok; archive owed).
- 2026-09-21 (Claude, Pi deploy): `/health.a10` is live on the Pi:
  `{reachable: true, consecutive_failures: 0, last_ok_at: null, last_error: null}`
  (no play since restart, as designed). Power-cycle proof still owed.
