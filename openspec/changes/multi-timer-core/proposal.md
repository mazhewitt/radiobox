# Multi-timer core: labelled collection, selectors, versioned persistence

## Why

`TimerService` is single-slot by construction (`Mutex<Option<Timer>>`): a
second "set a timer" silently replaces the first — spec'd v1 behaviour, but
wrong for a kitchen where two timers (pasta + oven) is the normal case.
Promoted from `.scratch/timer-improvements/03-multi-timer-core-service.md`
(part 1 of 3 of multi-timer; 04 fire pipeline and 05 intent surface follow).

Triage decision recorded 2026-07-21 (mazda): cap = 4 timers, **refuse at the
cap** — `set()` returns `AtCap` and the skill layer speaks a refusal; no
running timer is ever silently destroyed.

## What changes

- `TimerService` state: `Mutex<Option<Timer>>` → a small collection keyed by
  id (`Vec<Timer>` at kitchen scale). `Timer` gains
  `label: Option<String>` (`#[serde(default)]`).
- Every op gains a selector: explicit label (case-insensitive) → that timer;
  no selector + exactly one → that timer; no selector + several →
  most-recently-set timer for v-current voice behaviour, with an
  `Ambiguous { candidates }` variant available for issue 05's clarify
  follow-up. `set` adds instead of replacing; at the cap (4) it returns
  `AtCap` and the skill layer refuses politely.
- Persistence: versioned envelope `{ "version": 2, "timers": [...] }` with a
  compat read of the old bare-`Timer` shape (a naive format change would
  silently drop a running timer across the upgrade deploy). Load never
  crashes.
- `tick_at` returns `Vec<TimerFireEvent>` so two timers expiring in the same
  second both fire; `spawn_poller` forwards each (consumption policy is
  issue 04's problem).
- `Clock` injection unchanged; `snapshot_with_remaining` (landed 2026-07-21)
  ports to the selector model.
- `stop_everything` cancels all timers.
- Voice surface intentionally UNCHANGED beyond capacity: the existing
  single-timer commands operate on the only/most-recent timer; label-aware
  utterances and disambiguation dialogue are issue 05.

## Impact

- Affected spec: `voice-timers` (drop "exactly one timer" / set-replaces;
  add capacity-4 refuse-at-cap and most-recent addressing)
- Affected code: `crates/radiobox-orchestrator/src/timer/service.rs`,
  `src/skills/timer.rs`, `src/skills/stop_everything.rs`,
  `src/server.rs` poller wiring
- Migration: v1→v2 state-file compat read (one running timer becomes a
  single-element collection)
- Rollback (conscious decision, 2026-07-21): rolling back to a pre-envelope
  build after a v2 file has been written is LOSSY-BUT-SAFE — the old
  loader's load-never-crashes rule discards the envelope as unparseable
  and starts with no timers (warn logged, no crash). Accepted: timers are
  short-lived kitchen state; preserving them across a rollback isn't worth
  a dual-format writer. The `version` field is informational (not validated
  on load) until a future format actually needs dispatch.
