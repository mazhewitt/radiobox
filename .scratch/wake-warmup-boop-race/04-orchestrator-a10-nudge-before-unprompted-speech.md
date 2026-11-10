# Nudge the A10 gate from the orchestrator before unprompted speech (WhatsApp turns, `/say`)

Status: code landed 2026-11-10, Pi live check during a deaf spell outstanding (ready-for-human) — was: ready-for-agent (decided as plan item 3 of `02`'s "Revised fix plan", 2026-10-18; split out 2026-10-19 so 02 can close on its prod week)
Priority: low–medium
Reported: 2026-10-19
Reporter: Claude (split from 02)

## Problem

Issue 02 fixed the A10 "deaf spell" for wakes and timer chimes. The satellite
sends `setPlayerCmd:resume` (only on `mode=60` + `status=stop`) at
`start_warmup` and `/chime/start`, and that is prod-confirmed. Speech the
orchestrator starts **without** a wake still relies on the piper lead-in
alone:
- WhatsApp-initiated turns whose result or error is spoken in the kitchen
  (`whatsapp_inbound.rs`, which already marks the scope for a piper lead-in
  because "a WhatsApp turn has no wake word");
- `POST /say` (`crates/radiobox-orchestrator/src/http/mod.rs:44` → `say::post_say`).

In a deaf spell that lead-in can't open the gate (it is also ~8 dB RMS under
the poke; see 02 "New facts"). So the head of the message, or all of it, is
expected to be lost. This is inferred from the mechanism and hasn't been
observed in prod yet.

## Plan (from 02)

- Before dispatching unprompted speech, nudge through the orchestrator's
  existing A10 client in `crates/radiobox-orchestrator/src/eq.rs`, which
  already does HTTPS with an unverified context plus HTTP fallback against
  `radiobox_a10_eq_host`.
- Apply the same guard as the satellite (`satellite/src/a10_gate.py`): read
  `getPlayerStatus` first and send `resume` only on `mode == "60"` and
  `status == "stop"`. In any other mode `resume` unpauses the A10's own
  stream, so the guard is load-bearing.
- Best-effort with a short timeout. It must never fail or noticeably delay
  the speech, and the piper lead-in stays.
- Log one line per attempt, matching the satellite's
  `warmup.a10_nudge result=sent|skipped|error`.
- Tests first, following the existing `eq.rs` test pattern: `resume` only on
  60 + stop, skipped on `play` and other modes, an unreachable A10 doesn't
  block or fail `/say`, and it is off when the A10 host is unset (VM).

## Verify

- A WhatsApp-initiated reply during a deaf spell is heard from its first word.
- The probe's cold/control arms show `first_play_ms: null` around that time,
  which confirms a deaf spell. Use the probe query in 02's Comments.

## Comments

### 2026-11-10 (scratch-loop, opus-implementer + adversarial-critic)

Fixed all four critic findings from the earlier attempt. The orchestrator now nudges the A10 line-in gate before unprompted speech (POST /say and WhatsApp turns): it reads getPlayerStatus and sends setPlayerCmd:resume only when mode == "60" and status == "stop". HTTPS (unverified cert) then HTTP, 1.5 s per request, 3 s overall, on a detached task the speech path never awaits. Logs one `warmup.a10_nudge result=sent|skipped|error turn_id=...` line per attempt; never feeds A10State, so /health is unaffected. Piper lead-in unchanged.

- Own kill switch: `EqConfig.gate_nudge_enabled` from `RADIOBOX_A10_GATE_NUDGE_ENABLED` (default off), rendered by orchestrator.env.j2 from `a10_gate_nudge_enabled` (false in all.yml, true in pi.yml), so the existing pi.yml rollback stops both nudges.
- /say tests fail when reverted (`hung_a10_does_not_delay_say` uses a raw TCP stub that never answers).
- turn_id captured before spawn and logged.
- WhatsApp call site test `allowlisted_dispatch_nudges_a10_line_in_gate`.
- Code in new `src/a10_gate.rs` (eq.rs would cross the 800-line tripwire).

Files: crates/radiobox-orchestrator/src/{a10_gate,eq,lib,whatsapp_inbound,whatsapp_inbound_tests,config/subsystems,http/say}.rs, tests/http_say_a10_nudge.rs, deploy pi.yml, orchestrator.env.j2, deploy/_lib/tests/test_satellite_defaults.py.
Tests: 10 a10_gate unit tests, the WhatsApp test, 2 /say integration tests, subsystems table assertions, deploy-lib template test. 15 mutations in the diff, all red. `make test-local` EXIT=0. Not run: `make test-all`, no deploy.
Rebutted: the .env.example part of finding 1 (it lists no RADIOBOX_* vars; deployed env comes from orchestrator.env.j2). Effect on unprompted speech in prod is inferred, not yet observed.
