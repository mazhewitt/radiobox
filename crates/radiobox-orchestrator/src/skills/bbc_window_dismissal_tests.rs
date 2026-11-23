//! A "no" to an episode question that has nowhere to fall back to — the
//! "shall I play the one before?" offer and the ambiguous-topic "which one?"
//! — closes the window and plays nothing.

use super::*;
use crate::follow_up::{
    classify, precheck_in_window, window_effect, DeciderError, FollowUpAction, WindowEffect,
};
use crate::on_demand::{EpisodeAsk, EpisodeAskKind};
use crate::resolve::Episode;

fn episode(pid: &str, title: &str) -> Episode {
    Episode {
        episode_pid: pid.to_string(),
        title: title.to_string(),
        subtitle: None,
        description: None,
        published_at: None,
        duration_s: Some(1680.0),
        heard: false,
        resume_from_s: None,
        last_played_at: None,
    }
}

fn ask(kind: EpisodeAskKind, first: Episode) -> EpisodeAsk {
    EpisodeAsk {
        kind,
        query: "more or less".to_string(),
        programme_id: "b006qshd".to_string(),
        candidate: first.clone(),
        latest: first,
    }
}

/// Reply "no" to the window `ask` opens; return the action and its effect.
fn reply_no(ask: &EpisodeAsk) -> (FollowUpAction, WindowEffect) {
    let c = bbc_episode_offer_outcome(IntentVia::Llm, ask)
        .follow_up
        .expect("the question opens a window")
        .clarification;
    let pre = precheck_in_window(&c, "no");
    let action = classify(
        &c,
        "no",
        pre,
        Err(DeciderError("must not be consulted".into())),
    );
    let effect = window_effect(&action);
    (action, effect)
}

// spec: episode-navigation/no-plays-nothing
#[test]
fn no_to_the_one_before_offer_closes_the_window_and_plays_nothing() {
    let before = episode("m004", "The one before");
    let (action, effect) = reply_no(&ask(EpisodeAskKind::BeforeNewest, before));
    assert_eq!(action, FollowUpAction::Dismiss, "nothing plays");
    assert_eq!(effect, WindowEffect::CloseNoTurn, "the window closes");
}

// spec: episode-navigation/an-ambiguous-topic-asks-with-up-to-three-titles
#[test]
fn no_to_an_ambiguous_topic_question_closes_the_window_and_plays_nothing() {
    let candidates = vec![
        episode("m009", "Seagulls and statistics"),
        episode("m008", "The seagulls return"),
        episode("m007", "Counting seagulls"),
    ];
    let first = candidates[0].clone();
    let (action, effect) = reply_no(&ask(EpisodeAskKind::Choose { candidates }, first));
    assert_eq!(action, FollowUpAction::Dismiss, "nothing plays");
    assert_eq!(effect, WindowEffect::CloseNoTurn, "the window closes");
}
