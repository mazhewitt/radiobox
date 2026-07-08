# Multi-timer core: TimerService collection, labels, versioned persistence

Status: needs-triage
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
