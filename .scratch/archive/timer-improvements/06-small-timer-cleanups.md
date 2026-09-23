# Small timer cleanups

Status: done (implemented 2026-09-24; all own items landed — items 2/4/5 live in issues 01/03/05) — was: ready-for-agent (item 3 code landed 2026-09-23; `i-didnt-catch-that` stale-note fix outstanding) — was: ready-for-agent (decided 2026-09-23, Maz — item 3: starting a timer silences a ringing chime; `i-didnt-catch-that`: NOT dead, keep the bake, fix the stale notes; see Comments). Items 2/4/5 still belong to issues 01/03/05.
Was: ready-for-human (relabelled 2026-08-05) — nothing here is loop-able.
Item 1 is DONE (2026-07-21, scratch-loop, see Comments); items 2/4/5 fold into
issues 01/03/05 and should be done there, not here; item 3 and the
`i-didnt-catch-that` manifest item each need a one-line decision first. The
old `ready-for-agent` label kept pulling the loop back to a file with no
actionable work in it.
Reported: 2026-07-07
Reporter: mazda (from the timer-stack review session)

Mechanical items from the review. Each is independently small; fold them
into whichever of issues 01/03 touches the same file, or do as a
standalone cleanup pass.

## 1. `execute_query_timer` bypasses the injected Clock

`crates/radiobox-orchestrator/src/skills/timer.rs:432` calls
`chrono::Utc::now()` directly on the snapshot instead of going through
`TimerService`'s injected `Clock` — the only clock-abstraction bypass in
the stack, and it makes the query arm untestable with `FixedClock`.
Fix: add a service method returning snapshot + remaining evaluated at the
service clock (`remaining()` already exists; the arm also needs
`is_paused`), and use it.

## 2. Duplicated playable→tool-name mapping + stringly envelopes

`dispatch_timer`'s match (skills/timer.rs:298-315) and `timer_tool_name`
(skills/timer.rs:328-338) duplicate the same six-arm mapping; the six
`execute_*` arms hand-assemble `json!` envelopes with overlapping fields
(`command`, `state`, `canned_ack`, `had_timer`, …). Introduce a small
typed response builder so multi-timer's new fields (`label`,
`timer_count`) don't drift across arms and tests. Do this as part of
issue 01's envelope rework if convenient.

## 3. Setting a new timer while the chime is ringing doesn't silence it

`execute_start_timer` (skills/timer.rs:340-351) doesn't check
`chime.is_active()` — only cancel does (skills/timer.rs:353-359).
"Jarvis, set another 5 minutes" while the alarm rings is a plausible
kitchen utterance; today the chime keeps ringing under the new timer's
ack. Needs a one-line spec decision (probably: starting a timer silences
a ringing chime, same rationale as cancel) + test. Interacts with issue
04's overlap policy — if 04 is imminent, decide it there instead.

## 4. No-op state writes

`extend` / `pause` / `resume` on empty state still call `persist`
(service.rs:189-230 — the `None` branch re-runs `remove_file`).
Harmless wasted I/O; skip persist when nothing changed. Trivial;
worth folding into issue 03's service rewrite rather than doing alone.

## 5. Scoped-prompt duplication

`TIMER_SCOPED_SYSTEM_PROMPT` (skills/timer.rs:35-64) duplicates
`TIMER_PROMPT_FRAGMENT` (radiobox-common/src/skill_prompts.rs:275-300)
nearly verbatim. Tracked properly as part of issue 05 (it must be fixed
before multi-timer prompt edits); listed here so it isn't lost if 05 is
deferred.

## Discovered during issue 01 (2026-07-07)

`i-didnt-catch-that` is baked in `manifest.toml [timers_fixed]` but is never
dispatched as a canned WAV — the "I didn't catch that." error phrase goes
through Piper via `confirmation.rs::speak_error` (no canned short-circuit for
errors). It's therefore dead-weight in the manifest today. The issue-01 drift
test explicitly exempts it (see `canned_lookup.rs` step 2c). Either wire error
phrases through a canned short-circuit or drop the bake — small standalone
cleanup.

## Comments

**2026-07-21 (scratch-loop iteration 3):** Item 1 implemented — new
`TimerService::snapshot_with_remaining()` (thin composition of `snapshot()` +
`Timer::remaining` at the injected clock, ZERO-clamped on expiry);
`execute_query_timer` uses it and the `chrono::Utc::now()` bypass is deleted
(no `Utc::now()` left in skills/timer.rs). Envelope + ack unchanged. TDD:
red (E0599 no such method) → green. Implementer: qwen-implementer (RED round;
supervisor implemented GREEN directly). Tests: 4 FixedClock tests incl. the
paused-freeze case the issue called out (added post-critic); full crate 1039+
passed / 0 failed; `make test-local` green.

Critic dismissal on the record: `openspec/specs/voice-timers/spec.md:107`
mentions the old seam "TimerService::snapshot + Timer::remaining" — stale
implementation reference (behaviour unchanged; also a pre-existing violation
of "specs describe capabilities, not implementation"). Deliberately NOT
fixed here: issue 03's multi-timer promotion deltas voice-timers anyway and
should drop that implementation mention wholesale.

Remaining in this file: item 3 + `i-didnt-catch-that` need one-line
decisions; items 2/4/5 belong to issues 01/03/05.

- 2026-09-23 (Maz, via Claude, triage Q&A): **both remaining decisions made → ready-for-agent.**
  - **Item 3: starting a timer while the chime rings silences it**, same rationale as cancel
    (you spoke to the box about timers, so you heard it). In `execute_start_timer`
    (`skills/timer.rs:369`, cancel's check is at `:422`) stop the chime when
    `ctx.state.chime.is_active()`, then start the new timer; keep the start ack (no extra
    phrase). Duck/restore must stay balanced. ADDED scenario on `openspec/specs/voice-timers`
    ("Starting a timer while the chime rings silences it") via a small `/opsx:propose`, or a
    direct spec edit if the loop's convention allows. Tests: chime active + start → chime
    stopped + new timer running; chime idle + start → unchanged. Independent of issue 04's
    overlap policy (04 is deferred behind 02/m5-ultra); 04 can revisit if multi-ring changes it.
  - **`i-didnt-catch-that`: the "dead weight" premise is WRONG — keep the bake.** Maz chose
    "drop the bake" on the premise above, but the WAV *is* played: by the satellite on the
    double no-speech bail (`satellite/src/canned.py:172`, `openspec/specs/wake-word-loop/spec.md:410,445`).
    Dropping it would silently remove that cue. So the action is the opposite cleanup: correct
    the stale notes that call it unused — the exemption comment in
    `crates/radiobox-orchestrator/src/canned_lookup.rs:172-181` (say it is exempt because the
    *satellite*, not the orchestrator, dispatches it) and the note in
    `openspec/specs/spoken-response/spec.md:139` ("no code path emits this WAV" / "remove it from
    the manifest in a follow-up"). Comment/spec-prose only; no behaviour change.
  - After both land this file has nothing of its own left → archive it (items 2/4/5 already
    live in 01/03/05).


- 2026-09-23 (scratch-loop, opus-implementer + adversarial-critic): **item 3 landed.**
  `execute_start_timer` (`crates/radiobox-orchestrator/src/skills/timer.rs`) is now async and
  mirrors cancel: if `ctx.state.chime.is_active()` it awaits `chime.silence()`, then starts the
  timer; start ack unchanged; volume restore left to the chime task so duck/restore stay
  balanced. Result JSON gains `silenced_chime` (both created and at-cap branches). Spec delta:
  `openspec/changes/start-timer-silences-chime/` (ADDED requirement "Starting a timer silences
  an active chime", ringing + idle scenarios; `openspec validate --strict` passes;
  `openspec/specs/` untouched). Tests (`tests/http_say_timer.rs`, fake satellite counting
  `/chime/stop`): `say_start_timer_while_chime_rings_silences_chime`,
  `say_start_timer_without_chime_does_not_stop_chime` — red before (0 stops vs 1; missing
  field), green after; 14/14 http_say_timer, 16/16 skills::timer unit. Mutation test: 2
  mutations, all red. Gate: `make test-local` exit 0. No contracts changed.
  **Deferred:** the `i-didnt-catch-that` stale-note fix (canned_lookup.rs comment +
  spoken-response spec prose via a change delta) — next iteration; then archive this file.

- 2026-09-24 (scratch-loop, opus-implementer): **`i-didnt-catch-that` stale-note fix landed; file archived.** Premise re-checked first: `satellite/src/canned.py` `play_didnt_catch_that()` plays `_CANNED_BY_ID["i-didnt-catch-that"]` on the double no-speech bail. The step-2c exemption comment in `crates/radiobox-orchestrator/src/canned_lookup.rs` now says the satellite plays it, so it must stay baked, and the `continue` is unchanged. The spec prose is fixed through `openspec/changes/fix-stale-didnt-catch-that-note/`, a MODIFIED delta of "Timer acknowledgements use canned WAVs, not Piper". It copies the whole requirement, and a diff against the main spec shows the one note is the only change. `openspec validate --strict` passes. Tests: `cargo test -p radiobox-orchestrator --lib canned_lookup` 4/4; `make test-local` EXIT=0, all legs green. No new test because nothing behaves differently. Nothing of its own is left in this file.

