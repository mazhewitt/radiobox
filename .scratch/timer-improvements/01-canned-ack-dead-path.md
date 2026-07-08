# Bug: timer (and stop-everything) canned acks are never played

Status: fixed
Reported: 2026-07-07
Reporter: mazda (from the timer-stack review session)

## Symptom

"Hey Jarvis, set a 10 minute timer" never says "Timer set for ten minutes".
The user hears the speech-end tick plus the satellite's *random generic*
deferred ack — the specific confirmation WAV, baked and shipped in the
satellite image, is never played. Same for `timer-cancelled.wav`,
`timer-paused.wav`, `timer-resumed.wav`, `no-timer-running.wav`,
`added-N-minutes.wav`, and `stopped-everything.wav`.

## Root cause

The timer skill returns the WAV as a *filename string in the result envelope*
(`canned_ack: "timer-set-10-minutes.wav"`,
`crates/radiobox-orchestrator/src/skills/timer.rs:344-351`; also
`skills/stop_everything.rs:136`), but no code path plays it:

- Orchestrator: `maybe_speak_tts_fallback`
  (`src/http/listening.rs:234-244`) reads `canned_ack` only to decide
  whether Piper is needed — it speaks the fallback phrase when canned is
  null and does **nothing** when canned names a WAV.
- Satellite: `dispatch()` (`satellite/src/wakeword.py:675`) parses only the
  follow-up signal from the `/listen` response; `canned_ack` is ignored.

This was a **documented open follow-up that never got closed**: see the
"Known gap" note after task 5.5 in
`openspec/changes/archive/2026-05-10-voice-timers/tasks.md` — at the time
there was no satellite endpoint to play a *named* WAV. That endpoint has
existed since `concurrent-canned-confirm` landed `/play-canned/<id>`
(commit aca2996), and the manifest ids are already present in
`sounds/canned/manifest.toml` under `[timers_fixed]` / `[timers_set]` /
added-minutes entries. The WAVs are baked into the satellite image at
`/opt/radiobox/canned/`.

Why tests didn't catch it: `tests/http_say_timer.rs` asserts the JSON
envelope (`canned_ack` field value), not that anything audible is
dispatched — the tests lock the wrong contract.

## Recommended fix (unification, not a point patch)

Don't just strip `.wav` and call `play_canned` from the timer arms — that
would create a third ack path. Route timer acks through the existing
confirmation seam, which already owns canned-vs-Piper, supersede gating,
spans, and fallback:

1. Replace `Ack { canned: Value, fallback_phrase: Option<String> }`
   (`src/timer/ack.rs:14-21`) with a proper enum — e.g.
   `Canned { id: &'static str/String, phrase: String }` / `Speak(String)` —
   ids **without** the `.wav` suffix, matching manifest ids. Carrying the
   phrase on the canned variant gives automatic Piper fallback when a WAV
   404s (dispatch_confirmation already has this ladder).
2. Have the timer dispatch arms return the ack via
   `SkillOutcome.confirmation` (or call `dispatch_confirmation` directly,
   as weather does), instead of stuffing `canned_ack` /
   `tts_fallback_phrase` into the result JSON. Extend
   `canned_lookup` / `dispatch_confirmation` so a skill can request a
   canned id directly (today the lookup is keyed on confirmation *text*).
3. Extend the drift test (`canned_lookup.rs::tts_canned_lookup_matches_manifest`)
   to cover the timer ids — the absence of a drift test on this path is
   exactly why the dead path survived 2 months.
4. Delete `maybe_speak_tts_fallback` and drop the envelope fields as the
   playback contract (keep as diagnostics if the http tests want shape
   stability, but rewrite the tests to assert the dispatch, e.g. via a stub
   satellite asserting `POST /play-canned/timer-set-10-minutes`).
5. Also route `stop_everything`'s `stopped-everything.wav` the same way.

## Test surface (TDD)

- Failing test first: stub satellite + `/say "set a 10 minute timer"` →
  assert `POST /play-canned/timer-set-10-minutes` arrives (mirror the
  `ChimeCoordinator` stub-server pattern in `src/chime.rs` tests).
- Piper fallback preserved: unusual duration (47 min) → Piper `/speak`
  called with "Timer set for 47 minutes" (existing behaviour, keep green).
- query_timer stays Piper-only.
- Drift test covers every timer canned id.
- `make test-local`, then `make test-all` per CLAUDE.md.

## Notes

- The satellite's deferred-ack machinery (`schedule_deferred_ack`,
  wakeword.py:936-958) cancels the generic ack when a `/play-canned`
  arrives — so fixing this also stops the generic ack from playing on
  timer turns, no extra work needed.
- Epoch/supersede gating comes for free once dispatch goes through
  `play_canned` (it stamps the turn epoch) / `dispatch_confirmation`.

## Comments (2026-07-07, fix landed)

Fixed by unifying timer + stop-everything acks onto the confirmation seam
(the recommended approach, not a point patch):

- `timer/ack.rs`: `Ack` is now an enum `Canned { id, phrase } / Speak(String)`
  with **bare** manifest ids (no `.wav`). Added fixed-ack constructors
  (`ack_cancelled/paused/resumed/no_timer/stopped_everything`),
  `all_timer_canned_ids()` (drift-test source of truth), and
  `Ack::into_confirmation()`.
- `Confirmation.canned_id_hint` widened `Option<&'static str>` → `Option<String>`
  so a skill can name a per-instance id (`timer-set-10-minutes`).
- `confirmation.rs`: extracted `try_canned_by_id`; added
  `dispatch_confirmation_hinted(&Confirmation)` that honours the hint, then
  falls back to text→id lookup, then Piper. The `/listen`, `/say`, and
  `/whatsapp/inbound` confirmation branches all route through it.
- `timer.rs` / `stop_everything.rs`: arms emit the ack via
  `SkillOutcome.confirmation`; the dead `canned_ack` / `tts_fallback_phrase`
  envelope fields are gone.
- Deleted `maybe_speak_tts_fallback` (the dead reader) and its callers; the
  WhatsApp path now mirrors voice/say through the confirmation seam.
- Extended the manifest-drift test to every timer canned id (both directions),
  closing the gap that let this survive two months.

Test surface (all green under `make test-local`):
- `tests/http_say_timer.rs` + `tests/http_listen.rs` rewritten to assert the
  **audible** contract — a stub satellite records `POST /play-canned/<bare-id>`
  for canned durations, Piper `/speak` for unusual durations + `query_timer`.
  New `http_common` helpers: `spawn_canned_satellite`, `spawn_piper_ok`,
  `config_with_tts_satellite`.
- `timer::ack` unit tests + `canned_lookup` drift test cover the enum + ids.

Verification note: `make test-local` fully green. `make test-all` fails only at
`follow-up-clarify-e2e.sh` "class 3" — the real-Gemma decider mis-classifying a
spoken "BBC Radio 4" reply as cross-talk. That stage runs against the
**already-deployed** VM (test-all does not redeploy), so it isn't running this
change, and the path (ASR + follow-up decider) is outside this fix's blast
radius. It matches the documented Gemma nvfp4 / KV-cache nondeterminism. Live
`/play-canned` verification needs a VM deploy first (handoff's `verify` step) —
not yet done.

### Critic follow-ups addressed (2026-07-07)

A critic pass returned "ship with caveats" (no blockers). Closed the two
"should address" items:
- Added explicit cancel-ack assertions on the real timer path in
  `http_say_timer.rs`: canned-success path asserts `cancel_ack == 0`; the
  Piper-fallback path polls for the fire-and-forget `cancel_ack >= 1`.
- Added a `whatsapp_inbound` regression test
  (`confirmation_bearing_skill_dispatches_canned_wav_and_wa_reply`) covering
  the seam migration: a confirmation-bearing skill sent via WhatsApp now both
  dispatches the canned WAV to the kitchen (`/play-canned/timer-set-10-minutes`)
  AND fans the confirmation text to the group chat. This is the deliberate
  scope expansion (6 pre-existing `confirmation: Some` skills now mirror to the
  WhatsApp path) — now regression-covered rather than inferred.

### Live-VM verification (2026-07-08) — DONE, canned path confirmed

Deployed the dirty build (`radiobox-orchestrator:...-dirty-1783488343`) to
`radiobox-vm` via `make deploy-vm`; all 7 services healthy. Drove `/say`
against `http://radiobox-vm:8080` (regex-claimed, no Gemma):

- `set a 10 minute timer` → `result.tts = {voice:"canned", success:true}` —
  the satellite accepted `/play-canned/timer-set-10-minutes` (202). Confirmed
  by the orchestrator `orch.tts.confirm` span (ok=true, 1ms) and the wakeword
  (satellite) "result playback ... stopped" log. `47 minute timer` likewise
  canned (manifest covers 1–60; the issue's "47 min = unusual" example
  predates the range extension).
- `cancel the timer` → `voice:"canned"` (no-timer-running / timer-cancelled
  dispatched, 202).
- Dead envelope fields gone: result carries only
  `command/duration_secs/timer_id/tts` — no `canned_ack`, no
  `tts_fallback_phrase`.
- Genuinely unusual duration (`65 minute timer`) correctly routes to Piper
  (`tts.attempted=true`, targets the Piper URL; no canned dispatch).

The canned timer-ack dispatch — the whole subject of this issue — is verified
working end-to-end on real hardware. Piper-fallback verification was blocked
by a SEPARATE pre-existing dev-VM infra fault (Piper `/speak` hangs; see
`.scratch/piper-speak-hang-dev-vm.md`) — untouched by this change.
