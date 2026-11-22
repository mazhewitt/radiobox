# "What's playing?" sent from WhatsApp gets a reaction but no text reply

Status: code landed 2026-11-23, Pi deploy outstanding — was: ready-for-agent (2026-11-22 — behaviour already specified, orchestrator-only, offline-verifiable; one implementation choice left to the implementer, see "What to build")
Priority: medium (major out-trade: a WhatsApp command does not do what it is for)
Reported: 2026-11-22
Reporter: claude (spec-trace run 3, `.scratch/spec-traceability/runs/run3-remaining-user-facing/whatsapp-control/chunk-01/verdicts.json`)

## Symptom

Someone sends "what's playing?" to the WhatsApp control group. The kitchen
speaker says the answer and the message gets a ▶️ reaction, but no text comes
back to WhatsApp. The person asking remotely never learns what is playing.

## Cause

- `now_playing` speaks for itself: `crates/radiobox-orchestrator/src/skills/now_playing.rs`
  (around line 137) calls `dispatch_confirmation` directly and returns an
  outcome with `confirmation: None`.
- The WhatsApp fan-out only sends a reply when the outcome has a confirmation:
  `crates/radiobox-orchestrator/src/whatsapp_inbound.rs:279`
  (`if let Some(confirmation) = &outcome.confirmation`). Its comment says
  skills that speak themselves "stay silent here — no double-speak". That
  convention arrived with commit `26d2b446` (2026-07-08) and silently dropped
  the text reply for self-speaking skills.

## What the spec says (already correct; do not edit it)

`openspec/specs/whatsapp-control/spec.md`, scenario
`whatsapp-control/now-playing-replies-with-the-spoken-text-in-whatsapp`: the
kitchen TTS speaks the text, the orchestrator POSTs `/api/send` to the
originating chat with the same text, and stamps ▶️. The original design names
`now_playing` as the tool this is for
(`openspec/changes/archive/2026-05-17-add-whatsapp-control/design.md:116`,
"prose-output tools (`now_playing`, weather, etc.)").

## What to build

A WhatsApp-originated turn whose skill has already spoken must still send that
text to WhatsApp, exactly once, and must not make the kitchen speak twice.
How the text reaches `whatsapp_inbound.rs` is the implementer's choice; the
simplest is for the outcome to carry the text it spoke, marked as already
spoken, so the fan-out sends it without dispatching it again.

Check the other self-speaking skills while there. Weather also speaks through
`dispatch_confirmation` and returns `confirmation: None`
(`weather-forecast/skill-speaks-via-dispatch-confirmation-and-returns-confirmation-none`),
and the design lists it beside `now_playing`. If a weather question from
WhatsApp has the same gap, fix it in the same change and say so in the
Comments; the spec has no WhatsApp scenario for weather, so do not invent one.

Shopping-list is the skill the "no double-speak" comment names. Do not change
what it sends.

## Test surface

`crates/radiobox-orchestrator` WhatsApp inbound tests (search for
`whatsapp_inbound` tests and the bridge client double): a "what's playing?"
turn asserts one `/api/send` to the originating chat with the spoken text, one
kitchen confirmation, and the reaction. Failing test first; mutation-test it
(restore the `confirmation: None` path, confirm red).

When done, tag the test
`// spec: whatsapp-control/now-playing-replies-with-the-spoken-text-in-whatsapp`
and record it with `python3 scripts/spec_trace.py apply` and
`promote --method mutation`
(`.scratch/spec-traceability/03-spec-trace-tool-interface.md`). The fix needs
a Pi deploy to take effect; leave the issue open with that note.

## Comments

### 2026-11-23 (scratch-loop, opus-implementer + adversarial-critic)

Fixed: a WhatsApp "what's playing" turn now gets the spoken text back in the chat once, the kitchen speaks once, and the reaction still lands. New `SkillOutcome.reply_text: Option<String>` (crates/radiobox-voice/src/skill.rs) holds text a self-speaking skill already spoke; the WhatsApp fan-out in whatsapp_inbound.rs speaks+sends `confirmation`, else sends `reply_text` without speaking, else nothing (shopping-list unchanged). Other SkillOutcome literals set `reply_text: None`; voice and /say paths ignore it. now_playing sets it on the BBC branch, the spoken Spotify branch and the Spotify idle branches; with Spotify TTS suppressed it stays None (left alone).

Weather finding: on WhatsApp weather deliberately does not speak; prose sat in `result.spoken` and a comment wrongly claimed the fan-out delivered it, so the chat got nothing. weather/outcome.rs now copies it into `reply_text` (ok, fetch_failed, geocode_failed). No spec scenario added.

Tests: whatsapp_inbound_tests.rs::whats_playing_from_whatsapp_sends_spoken_text_once_and_speaks_once (red before); weather channel_dispatch_tests.rs::whatsapp_channel_records_zero_satellite_calls extended. Mutation: 2 mutations, all red. Spec trace ledger verified; scan gate passes. make test-local exit 0. Outstanding: Pi deploy.
