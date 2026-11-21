//! The threshold table for `episode_topic`, driven by the real More or Less
//! feed: the resolver's own `GET /programmes/b006qshd/episodes?limit=2000`
//! body captured from the VM's UK exit on 2026-09-13 (1,140 entries).
//!
//! Each row below names the decision class it pins and why that phrase proves
//! it. Together they cover every arm of `TopicDecision`, the unheard-before-
//! heard tie order, and the filler-stripping invariant. A change to `CONFIDENT`
//! or `MARGIN` must show up here as a failing row — that is the point of the
//! constants being constants.

use super::*;
use crate::resolve::EpisodeListing;

const LISTING_JSON: &str =
    include_str!("../../tests/fixtures/more-or-less-listing-2026-09-13.json");

fn listing() -> Vec<Episode> {
    serde_json::from_str::<EpisodeListing>(LISTING_JSON)
        .expect("the pinned More or Less listing fixture deserialises as a resolver listing")
        .episodes
}

fn find(episodes: &[Episode], pid: &str) -> Episode {
    episodes
        .iter()
        .find(|e| e.episode_pid == pid)
        .unwrap_or_else(|| panic!("fixture has no episode {pid}"))
        .clone()
}

fn pids(decision: &TopicDecision) -> Vec<String> {
    match decision {
        TopicDecision::Play(e) => vec![e.episode_pid.clone()],
        TopicDecision::Ask(es) => es.iter().map(|e| e.episode_pid.clone()).collect(),
        TopicDecision::Miss => Vec::new(),
    }
}

fn top_score(phrase: &str, episodes: &[Episode]) -> f32 {
    episodes
        .iter()
        .map(|e| score(phrase, e))
        .fold(0.0f32, f32::max)
}

/// PLAY row. "card shuffles" hits the title of exactly one entry in the whole
/// feed (w3ct9996, "Is every card shuffle unique?") — all phrase tokens in a
/// title is 1.0, and the next best entry is a 0.5 description graze, well
/// outside MARGIN. This is the spec's own confident-match scenario.
#[test]
fn card_shuffles_plays_the_card_shuffle_episode() {
    let episodes = listing();
    assert_eq!(top_score("card shuffles", &episodes), 1.0);
    assert_eq!(
        decide("card shuffles", &episodes),
        TopicDecision::Play(find(&episodes, "w3ct9996"))
    );
}

/// PLAY row, description-adjacent. "the seagulls" survives filler stripping to
/// one token that appears in exactly one entry's subtitle (m00316yd, the prison
/// recalls episode: "…European wildfires and thieving seagulls"). A subtitle hit
/// is 0.8, above CONFIDENT, and nothing else in 1,140 entries scores at all — so
/// on the REAL feed this is a confident play, not the ambiguous case the spec
/// uses it for illustratively. The Ask class is pinned by "brexit" below.
#[test]
fn the_seagulls_plays_the_only_seagull_entry() {
    let episodes = listing();
    let seagulls = find(&episodes, "m00316yd");
    assert_eq!(score("the seagulls", &seagulls), 0.8);
    assert_eq!(
        decide("the seagulls", &episodes),
        TopicDecision::Play(seagulls)
    );
}

/// ASK row. "brexit" is a single token in the titles of nine entries, all at
/// 1.0, so the top three by recency are offered and no more — "at most three".
#[test]
fn brexit_asks_with_the_three_newest_top_scorers() {
    let episodes = listing();
    let decision = decide("brexit", &episodes);
    assert_eq!(
        pids(&decision),
        vec!["p0m4jr6x", "p0h815h8", "p0f04x32"],
        "newest-first among the equal top scorers"
    );
    assert!(matches!(decision, TopicDecision::Ask(ref c) if c.len() == 3));
}

/// MISS row. No entry mentions a moon landing; the best anything does is half
/// the phrase ("moon" in a title, "landing" elsewhere) at 0.5, below CONFIDENT.
/// A partial match must not play something the listener did not ask for.
// spec: episode-navigation/no-topic-match-is-a-spoken-miss
#[test]
fn the_moon_landing_is_a_miss() {
    let episodes = listing();
    let top = top_score("the Moon landing", &episodes);
    assert!(
        top < CONFIDENT,
        "expected every entry below CONFIDENT for a phrase nothing covers, got {top}"
    );
    assert_eq!(decide("the Moon landing", &episodes), TopicDecision::Miss);
}

/// TIE-ORDER row. "sick leave" matches exactly one real entry (w3ct9995) at
/// 1.0; cloning it with `heard: true` makes a pair that scores identically, so
/// only the unheard-above-heard tiebreak can decide the order. The heard clone
/// is placed FIRST in the input, so input order cannot produce a pass.
// spec: episode-navigation/unheard-outranks-heard-at-equal-score
#[test]
fn sick_leave_names_the_unheard_entry_before_the_heard_one() {
    let real = listing();
    let unheard = find(&real, "w3ct9995");
    let heard = Episode {
        episode_pid: "w3ct9995-heard-clone".to_string(),
        heard: true,
        ..unheard.clone()
    };
    let episodes = vec![heard.clone(), unheard.clone()];

    assert_eq!(score("sick leave", &unheard), score("sick leave", &heard));
    assert_eq!(
        decide("sick leave", &episodes),
        TopicDecision::Ask(vec![unheard, heard])
    );
}

/// FILLER row. The scoped extraction returns whatever the listener said, so
/// these three shapes must be the same query.
#[test]
fn leading_filler_does_not_change_the_score_or_the_decision() {
    let episodes = listing();
    let target = find(&episodes, "w3ct9996");

    assert_eq!(strip_filler("about the card shuffles"), "card shuffles");
    assert_eq!(strip_filler("the one about card shuffles"), "card shuffles");
    assert_eq!(strip_filler("with the card shuffles"), "card shuffles");

    let baseline = score("card shuffles", &target);
    assert_eq!(baseline, 1.0);
    for phrase in [
        "about the card shuffles",
        "the one about card shuffles",
        "with the card shuffles",
        "About The Card Shuffles",
    ] {
        assert_eq!(score(phrase, &target), baseline, "score for {phrase:?}");
        assert_eq!(
            decide(phrase, &episodes),
            TopicDecision::Play(target.clone()),
            "decision for {phrase:?}"
        );
    }
}

/// Stripping never empties the phrase: a phrase that is nothing but filler
/// keeps its last word rather than becoming an empty query that matches
/// everything.
#[test]
fn strip_filler_keeps_a_phrase_that_is_only_filler() {
    assert_eq!(strip_filler("about"), "about");
    assert_eq!(strip_filler("the one"), "one");
    assert_eq!(strip_filler("  About  "), "about");
}

/// An empty listing cannot play anything.
#[test]
fn an_empty_listing_is_a_miss() {
    assert_eq!(decide("card shuffles", &[]), TopicDecision::Miss);
}

/// The programme's own name and the word "episode" are extraction
/// artefacts, never topics: alone they fall open, and inside a real
/// phrase they are removed before scoring (critic finding, 2026-09-13).
#[test]
fn the_programme_name_and_the_word_episode_are_not_topics() {
    for phrase in [
        "more or less",
        "More or Less",
        "the more or less episode",
        "episode",
        "the episode",
        "episodes",
    ] {
        assert_eq!(
            searchable_topic(phrase, "More or Less"),
            None,
            "{phrase:?} must not be searchable"
        );
    }
    assert_eq!(
        searchable_topic("the more or less about card shuffles", "More or Less").as_deref(),
        Some("card shuffles")
    );
    assert_eq!(
        searchable_topic("card shuffles episode", "More or Less").as_deref(),
        Some("card shuffles")
    );
    assert_eq!(
        searchable_topic("about the seagulls", "More or Less").as_deref(),
        Some("seagulls")
    );
    // And with the name removed the real fixture still resolves the topic.
    let listing = listing();
    match decide(
        &searchable_topic("the more or less about card shuffles", "More or Less").unwrap(),
        &listing,
    ) {
        TopicDecision::Play(e) => assert_eq!(e.episode_pid, "w3ct9996"),
        other => panic!("expected Play, got {other:?}"),
    }
}
