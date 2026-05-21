//! Compatibility re-export for `PlaybackIntent`.
//!
//! The canonical home of this enum and its state machine is
//! [`crate::listen_window`]. This module is a one-line re-export so the
//! historical path `crate::playback_intent::PlaybackIntent` keeps
//! resolving for callers that haven't been touched yet.

pub use crate::listen_window::intent::{PlaybackIntent, PriorState};
