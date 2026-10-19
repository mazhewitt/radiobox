# Nudge the A10 gate from the orchestrator before unprompted speech (WhatsApp turns, `/say`)

Status: ready-for-agent (decided as plan item 3 of `02`'s "Revised fix plan", 2026-10-18; split out 2026-10-19 so 02 can close on its prod week)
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
