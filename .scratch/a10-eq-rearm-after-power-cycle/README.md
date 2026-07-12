# A10 EQ stays off after an A10 power-cycle until the content profile changes

Status: ready-for-agent (2026-07-08)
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
