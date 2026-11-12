//! Continuation window (`.scratch/satellite-post-wake-endpointing/02`).
//!
//! Whisper marks a capture the satellite's VAD cut mid-phrase with a
//! trailing ellipsis ("put eggs on the..."). Such a transcript — when no
//! deterministic pre-claim matched it — is NOT routed: the orchestrator
//! holds the cut-off prefix and opens a tts-less follow-up window (the
//! satellite cues it with its listening boop) whose next
//! capture is JOINED to the prefix and routed as a normal command (full
//! router, pre-claims first). It never goes through the follow-up decider:
//! the joined text is a command, not an answer to a question.

use radiobox_voice::skill::{Clarification, ClarificationKind};

use crate::follow_up::{precheck, FollowUpAction, PreCheck};

/// How long the continuation window stays open (matches the BBC
/// clarification window).
pub const CONTINUATION_WINDOW_MS: u64 = 10_000;

/// `skill` id recorded on a continuation's pending clarification.
pub const CONTINUATION_SKILL: &str = "continuation";

/// `Some(prefix)` when `stripped` (the post-wake-strip transcript) ends in
/// whisper's truncation marker (`...` or `…`) and no deterministic
/// pre-claim matched it. The prefix drops the marker and any trailing
/// punctuation/space; an empty prefix ("hey jarvis...") is NOT a
/// continuation.
pub fn continuation_needed(stripped: &str, preclaim_matched: bool) -> Option<String> {
    if preclaim_matched {
        return None;
    }
    let trimmed = stripped.trim_end();
    let body = trimmed
        .strip_suffix("...")
        .or_else(|| trimmed.strip_suffix('…'))?;
    let prefix = body.trim_end_matches(|c: char| c.is_whitespace() || c.is_ascii_punctuation());
    if !prefix.chars().any(char::is_alphanumeric) {
        return None;
    }
    Some(prefix.trim_start().to_string())
}

/// What a capture spoken into a continuation window does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContinuationReply {
    /// Stop / dismissal / courtesy: honour it and drop the prefix.
    Close(FollowUpAction),
    /// Route this joined text through the full router.
    Join(String),
}

/// Resolve a reply against the held `prefix`.
pub fn resolve_continuation_reply(prefix: &str, reply: &str) -> ContinuationReply {
    match precheck(reply) {
        PreCheck::Stop => ContinuationReply::Close(FollowUpAction::Stop),
        PreCheck::Dismissal => ContinuationReply::Close(FollowUpAction::Dismiss),
        PreCheck::Courtesy => ContinuationReply::Close(FollowUpAction::Courtesy),
        _ => ContinuationReply::Join(format!("{} {}", prefix.trim(), reply.trim())),
    }
}

/// The pending payload a continuation window stores.
pub fn continuation_clarification(prefix: &str) -> Clarification {
    Clarification {
        skill: CONTINUATION_SKILL.to_string(),
        kind: ClarificationKind::Continuation,
        candidates: vec![],
        original_query: prefix.to_string(),
        prompt_spoken: String::new(),
        rounds_used: 0,
        on_dismiss: None,
    }
}

#[cfg(test)]
#[path = "continuation_tests.rs"]
mod tests;
