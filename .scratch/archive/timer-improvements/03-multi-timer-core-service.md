# Multi-timer core: TimerService collection, labels, versioned persistence

Status: DONE (2026-07-21, scratch-loop) — implemented + spec synced via `openspec/changes/archive/2026-07-21-multi-timer-core/` (all 4 task groups complete: collection/selectors/refuse-at-cap, v2 persistence envelope + legacy migration, same-tick multi-fire, voice-timers spec sync). Issues 04 (fire pipeline) and 05 (intent surface) build on this.
Reported: 2026-07-07
Reporter: mazda (from the timer-stack review session)

Part 1 of 3 of multi-timer (see 04 fire pipeline, 05 intent surface).
Pure Rust, no LLM-surface changes — can land behind the existing
single-timer voice commands ("the timer" = the only/most-recent timer).

## Current state

`TimerService` (`crates/radiobox-orchestrator/src/timer/service.rs`) is
single-slot **by construction**: `state: Mutex<Option<Timer>>`
(service.rs:89), and all seven ops (`set` / `cancel` / `pause` / `resume` /
`extend` / `remaining` / `tick`) implicitly address "the" timer.
`Timer` already carries `id: Uuid` (good), but no label. `set()`
silently replaces any running timer (spec'd v1 behaviour).

## Changes

1. **State**: `Mutex<Option<Timer>>` → a small collection keyed by id
   (`Vec<Timer>` is fine at kitchen scale). Add `label: Option<String>`
   to `Timer` (`#[serde(default)]` for compat).
2. **API**: every op gains a selector. Suggested semantics:
   - explicit label → match by label (case-insensitive)
   - no selector + exactly one timer → that timer
   - no selector + several → return an `Ambiguous { candidates }` variant
     for the skill layer to turn into a clarify follow-up (issue 05)
   - `set` no longer replaces; it adds (cap the count, e.g. 4, and decide
     replace-vs-refuse at the cap)
3. **Persistence**: current file is a bare `Timer` JSON object.
   Move to a versioned envelope `{ "version": 2, "timers": [...] }` with a
   **compat read of the old bare-object shape** — `load_from_disk`
   (service.rs:110) discards anything it can't parse, so a naive format
   change silently drops a running timer across the upgrade deploy.
   Keep the load-never-crashes rule.
4. **Poller/tick**: `tick_at` (service.rs:247) returns
   `Option<TimerFireEvent>` — change to `Vec<TimerFireEvent>` so two
   timers expiring in the same second both fire; `spawn_poller` forwards
   each. (Consumption policy is issue 04's problem.)
5. Keep the `Clock` trait injection exactly as-is — the FixedClock test
   pattern in service.rs tests carries over.

## Test surface

Extend the existing unit tests in service.rs (they're good):
- two timers count down independently; pause one, other keeps running
- selector semantics incl. ambiguous case
- old-format state file loads as a single unlabelled timer (migration)
- v2 roundtrip with labels
- same-tick double fire emits two events
- cap behaviour

## Notes / interactions

- `stop_everything` (`src/skills/stop_everything.rs:118`) calls
  `timer_service.cancel()` — becomes cancel-all.
- `execute_query_timer` (`src/skills/timer.rs:432`) bypasses the injected
  clock with `chrono::Utc::now()` (see issue 06) — fix while the API
  changes anyway: give the service a snapshot-with-remaining method
  evaluated at the service clock.
- Spec delta: `openspec/specs/voice-timers/spec.md` currently mandates
  "v1 SHALL support exactly one timer" and set-replaces — needs a delta
  when this promotes to an OpenSpec change.

## Comments

**2026-07-21 (mazda, triage decision):** Cap behaviour decided — **refuse at
the cap** (cap = 4). `set()` at the cap returns `Err(AtCap { candidates })`
and never destroys a running timer; the skill layer speaks a refusal ("You
already have four timers — cancel one first."). Rationale: in a kitchen,
silently evicting a running timer someone set is worse than one extra voice
exchange. This unblocks the spec delta (voice-timers "exactly one timer" →
labelled collection, cap 4, refuse-at-cap) — promote via OpenSpec before
implementation.

**2026-07-21 (scratch-loop iteration 8):** Promoted to
`openspec/changes/multi-timer-core/` (proposal + voice-timers delta + tasks)
and task group 1 implemented — `Mutex<Vec<Timer>>` (cap 4), `label` field,
`Selector{Label|MostRecent|RequireUnambiguous}` → `Selected{One|None|
Ambiguous}` on every op (skill layer owns the defaulting policy, passes
MostRecent everywhere), `SetOutcome::AtCap` refusal ("You already have four
timers — cancel one first.", Piper — no canned entry), `stop_everything`
cancels all, `snapshot_with_remaining` ported (paused-freeze preserved).
Implementer: Sonnet subagent (1 round) + two direct post-critic fixes:
MostRecent now selects the LAST vec element (insertion order = set order)
instead of max-by-`started_at`, which `resume_at` mutates — a
paused-and-resumed older timer would have outranked a genuinely newer one;
plus a duplicate-label→Ambiguous test. 56 timer unit tests + AtCap/cancel-all
HTTP tests; full crate 1225+ green; make test-local green ×2.

TEMPORARY (until group 2): persistence still writes the legacy bare shape
for 0/1 timers and SKIPS the write with a WARN-once for ≥2 — a crash in a
multi-timer window loses the extras. Groups 2 (v2 envelope + compat read,
folds in 06 item 4) and 3 (tick_at → Vec, same-tick double fire) are the
next loop iterations; then sync the delta into the main spec (also dropping
the stale `TimerService::snapshot + Timer::remaining` mention, per 06's
dismissal note) and archive.

**2026-07-21 (scratch-loop iterations 9-10):** Groups 2-4 complete. v2
persistence envelope `{version:2, timers:[...]}` with legacy bare-Timer
compat read (a running timer survives the upgrade deploy; rollback is
lossy-but-safe by recorded decision), no-op ops never touch disk, and the
group-1 multi-timer data-loss window is closed (regression test restores
two timers across a restart). `tick_at` → `Vec<TimerFireEvent>`: same-tick
double expiry emits both events (insertion order), poller forwards each
(channel-level test). Main voice-timers spec synced: exactly-one-timer +
set-replaces requirements replaced with cap-4/add/refuse + most-recent
addressing + v2 persistence + double-fire scenarios; stale
`TimerService::snapshot + Timer::remaining` implementation mention dropped
(per 06's dismissal note). Change archived as
`2026-07-21-multi-timer-core`. Timer tests 64; crate 1057+; make
test-local green throughout.
