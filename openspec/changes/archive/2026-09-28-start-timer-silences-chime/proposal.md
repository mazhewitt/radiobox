## Why

Starting a new timer while a finished timer's chime is ringing left the chime ringing. The user has just spoken to the box about timers, so they have heard the alarm. Cancel already silences the chime for this reason (`skills/timer.rs`, `execute_cancel_timer`). Source: `.scratch/timer-improvements/06-small-timer-cleanups.md` item 3 (decided 2026-09-23).

## What Changes

- `start_timer` silences an active chime (`chime.silence()`) and then arms the new timer. The start acknowledgement is unchanged. The result JSON gains `silenced_chime: bool`.
- With no chime active, start behaves exactly as before.

## Impact

- Affected specs: `voice-timers` (ADDED requirement).
- Affected code: `crates/radiobox-orchestrator/src/skills/timer.rs`.
- No resolver contract change.
