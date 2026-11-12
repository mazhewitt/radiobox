//! Tests for `continuation.rs` (`.scratch/satellite-post-wake-endpointing/02`).

use super::*;
use crate::follow_up::FollowUpAction;
use radiobox_voice::skill::ClarificationKind;

// ---- continuation window (.scratch/satellite-post-wake-endpointing/02) ----

#[test]
fn continuation_opens_for_each_prod_truncated_transcript() {
    // Post-strip forms of the three prod transcripts that ended in `...`.
    assert_eq!(
        continuation_needed("put eggs on the...", false).as_deref(),
        Some("put eggs on the")
    );
    assert_eq!(
        continuation_needed(
            "put tinned tomatoes and non-alcoholic fizz on the...",
            false
        )
        .as_deref(),
        Some("put tinned tomatoes and non-alcoholic fizz on the")
    );
    assert_eq!(
        continuation_needed("play...", false).as_deref(),
        Some("play")
    );
}

#[test]
fn continuation_accepts_both_ellipsis_forms_and_trims_punctuation() {
    assert_eq!(
        continuation_needed("put eggs on the…", false).as_deref(),
        Some("put eggs on the")
    );
    assert_eq!(
        continuation_needed("Put eggs on the, ...  ", false).as_deref(),
        Some("Put eggs on the")
    );
}

#[test]
fn no_continuation_without_a_trailing_marker() {
    assert_eq!(
        continuation_needed("put eggs on the shopping list", false),
        None
    );
    assert_eq!(continuation_needed("put eggs on the.", false), None);
    assert_eq!(continuation_needed("well... play radio 4", false), None);
}

#[test]
fn no_continuation_when_a_preclaim_matched() {
    assert_eq!(continuation_needed("stop...", true), None);
}

#[test]
fn no_continuation_for_an_empty_prefix() {
    assert_eq!(continuation_needed("...", false), None);
    assert_eq!(continuation_needed(" , …", false), None);
}

#[test]
fn continuation_reply_is_joined_to_the_prefix() {
    assert_eq!(
        resolve_continuation_reply("put eggs on the", " shopping list. "),
        ContinuationReply::Join("put eggs on the shopping list.".to_string())
    );
}

#[test]
fn continuation_reply_stop_dismissal_courtesy_drop_the_prefix() {
    assert_eq!(
        resolve_continuation_reply("put eggs on the", "stop"),
        ContinuationReply::Close(FollowUpAction::Stop)
    );
    assert_eq!(
        resolve_continuation_reply("put eggs on the", "never mind."),
        ContinuationReply::Close(FollowUpAction::Dismiss)
    );
    assert_eq!(
        resolve_continuation_reply("put eggs on the", "thank you"),
        ContinuationReply::Close(FollowUpAction::Courtesy)
    );
}

#[test]
fn continuation_clarification_holds_the_prefix_with_no_prompt() {
    let c = continuation_clarification("put eggs on the");
    assert_eq!(c.kind, ClarificationKind::Continuation);
    assert_eq!(c.original_query, "put eggs on the");
    assert!(c.prompt_spoken.is_empty());
    assert!(c.candidates.is_empty());
}
