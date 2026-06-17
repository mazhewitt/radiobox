//! Compatibility re-export for `PlaybackIntent`.
//!
//! The canonical home of this enum and its state machine is
//! [`crate::conversation`]. This module is a one-line re-export so the
//! historical path `crate::playback_intent::PlaybackIntent` keeps
//! resolving for callers that haven't been touched yet.

pub use crate::conversation::intent::{PlaybackIntent, PriorState};
