# A10 EQ stays off after an A10 power-cycle until the content profile changes

Status: mostly-done — NOT archived in the 2026-08-02 cleanup because one optional item is genuinely still open: the WARN-throttled "A10 unreachable for N consecutive plays" signal (see the two "Optional" bullets below). Everything else shipped 2026-07-21. Decide that one item and this directory closes. Original: done (implemented 2026-07-21 by the scratch-loop) — dedupe dropped, EQ applied on every play; spec synced via `openspec/changes/archive/2026-07-21-eq-reapply-on-every-play/`; optional unreachable-counter NOT implemented (still open below), see Comments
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
