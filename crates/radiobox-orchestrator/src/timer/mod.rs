//! Voice-timer state, persistence, and canned-ack mapping.
//!
//! Timer command recognition lives in Gemma (`crates/radiobox-voice`):
//! atomic tools (`start_timer`, `cancel_timer`, ...) are selected by
//! the LLM and dispatched directly to [`TimerService`] by the
//! orchestrator's `/listen` and `/say` handlers. See
//! `openspec/changes/voice-timers/design.md` (Decision 1, revised).

pub mod ack;
pub mod service;

pub use ack::{
    fire_announcement,
    ack_at_cap, ack_cancelled, ack_for_extend, ack_for_query, ack_for_set, ack_for_set_salvaged,
    ack_no_timer, ack_paused, ack_resumed, ack_stopped_everything, all_timer_canned_ids,
    humanise_duration, Ack,
};
pub use service::{
    spawn_poller, Clock, Selected, Selector, SetOutcome, SystemClock, Timer, TimerFireEvent,
    TimerService,
};
