## Why

Voice "set a new timer" already adds a second timer, but the chime coordinator ignores a fire that arrives while another chime rings, and the fire loop drops the timer's identity. Two overlapping timers today means the second never rings and neither says which it was. Source: `.scratch/timer-improvements/04-multi-timer-fire-pipeline.md` (refined 2026-11-11, Maz).

## What Changes

- Overlapping fires queue (FIFO); none is dropped. When the current ring is silenced or auto-ends, the next queued fire rings.
- Bare "stop" silences the current ring only; the next queued fire rings straight away. Nothing but the panic verb drains the queue.
- A timer that coexisted with another while pending announces itself after its chime ("Your 10-minute timer is done.", the label replacing the duration once labels exist). A lone timer stays chime-only.
- Cancelling a pending timer never silences another timer's ring.
- The panic verb also drops queued fires.

## Impact

- Affected specs: `voice-timers` (MODIFIED + ADDED requirements).
- Affected code: `crates/radiobox-orchestrator/src/chime.rs`, `server.rs` (fire loop), `timer/service.rs` (`coexisted` flag), `timer/ack.rs` (announcement phrase), `skills/timer.rs` (`execute_cancel_timer`), `skills/stop_everything.rs`.
- Announcement goes through the existing confirmation seam (`dispatch_confirmation`, Piper today). No resolver contract change.
