//! Relative episode STEPPING — the cursor and the pure selector resolution.
//!
//! Split out of [`super::episode_play`] (which keeps the heard-aware "play
//! X" decision table and the spoken phrasing) when `bbc-episode-stepping`
//! pushed that file past the 800-line tripwire. The seam is the question
//! each half answers: `episode_play` decides what a plain "play More or
//! Less" does, this module decides what "play the PREVIOUS More or Less"
//! does. Both are network-free and total.

use crate::episode_selector::{select_episode, Direction, EpisodeSelector, SelectErr};
use crate::resolve::{Episode, PlaybackSnapshot};

/// The stepping cursor: which episode of `programme_id` the user is "on"
/// right now, per design D2.
///
/// 1. the resolver's `/state` `episode_pid` while it is playing or paused
///    *that* programme — what they hear now is what they mean;
/// 2. otherwise the listing entry with the greatest `last_played_at`;
/// 3. otherwise `None` — nothing to step from.
///
/// `state` is `Option` because the `/state` read is allowed to fail; a failed
/// read simply drops to rule 2. An entry whose `last_played_at` is absent or
/// not RFC 3339 is skipped rather than treated as the epoch.
pub(crate) fn cursor_for(
    programme_id: &str,
    state: Option<&PlaybackSnapshot>,
    listing: &[Episode],
) -> Option<String> {
    if let Some(state) = state {
        if state.is_active() && state.programme_id.as_deref() == Some(programme_id) {
            if let Some(pid) = state.episode_pid.as_deref().filter(|p| !p.is_empty()) {
                return Some(pid.to_string());
            }
        }
    }

    listing
        .iter()
        .filter_map(|ep| {
            let at = ep.last_played_at.as_deref()?;
            let parsed = chrono::DateTime::parse_from_rfc3339(at).ok()?;
            Some((parsed, ep.episode_pid.clone()))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, pid)| pid)
}

/// What a classified selector resolves to against one edition's listing
/// (design D3). Pure and network-free: the caller has already fetched the
/// edition-filtered listing and worked out the cursor.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Selected {
    /// Play this episode, named, resuming from its own `resume_from_s`.
    Play(Episode),
    /// "next" while the cursor is already the newest of its edition: there
    /// is nothing newer, so offer the episode *before* it rather than
    /// refusing or silently replaying the newest.
    AskBeforeNewest { before: Episode },
    /// Nothing to play — spoken as "I couldn't find that episode.", never a
    /// fall back to the newest.
    Miss(MissReason),
}

/// Why a selector resolved nothing. The strings are the `episode.miss_reason`
/// span attribute values (design D3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MissReason {
    /// A relative ordinal with no cursor for this programme (nothing ever
    /// played, or the cursor is not in this edition's listing).
    NothingPlaying,
    /// A step off the older end of the listing, or "next" on the newest
    /// episode when it is the only item of its edition.
    OutOfRange,
    /// No episode published on or before the target date.
    NoEpisodeOnOrBeforeDate,
    /// The programme resolved only via the Tier 3 brand path, which has no
    /// episode listing to step through (design D3).
    Tier3,
    /// No listing entry matched the topic phrase (`bbc-episode-topic-and-list`).
    NoTopicMatch,
    /// Several listing entries matched the topic phrase equally well on a turn
    /// that cannot ask which one (`bbc-episode-topic-and-list` task 3.6). Only
    /// reachable with `can_ask == false` — a turn that CAN ask offers the
    /// choice instead — so no voice surface with a dialogue window produces it;
    /// a windowless voice turn that does speaks the same
    /// [`EPISODE_NOT_FOUND`](crate::skills::episode_play::EPISODE_NOT_FOUND)
    /// wording as any other miss. The titles are only ever read by the MCP
    /// refusal message, which names them so a caller that cannot be asked can
    /// still pick.
    AmbiguousTopic {
        /// The topic phrase as the caller said it.
        phrase: String,
        /// The tied candidate titles, in decide order (at most three).
        titles: Vec<String>,
    },
}

impl MissReason {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            MissReason::NothingPlaying => "nothing_playing",
            MissReason::OutOfRange => "out_of_range",
            MissReason::NoEpisodeOnOrBeforeDate => "no_episode_on_or_before_date",
            MissReason::Tier3 => "tier3",
            MissReason::NoTopicMatch => "no_topic_match",
            MissReason::AmbiguousTopic { .. } => "ambiguous_topic",
        }
    }
}

impl From<SelectErr> for MissReason {
    fn from(err: SelectErr) -> Self {
        match err {
            SelectErr::NothingPlaying => MissReason::NothingPlaying,
            SelectErr::OutOfRange => MissReason::OutOfRange,
            // The resolver's listing never reports coarse precision (its
            // `published_at` is RFC 3339 or absent), so this arm is
            // unreachable for a BBC listing; an undated page is honestly a
            // "nothing on or before that date".
            SelectErr::CoarsePrecision | SelectErr::NoEpisodeOnOrBeforeDate => {
                MissReason::NoEpisodeOnOrBeforeDate
            }
            // A topic phrase is scored by `on_demand_plan::plan_topic` before
            // `select_for` is reached, so this arm is unreachable today; it
            // keeps the mapping total.
            SelectErr::TopicNotPositional => MissReason::NoTopicMatch,
        }
    }
}

/// Resolve `selector` against one edition's `listing` (newest-first),
/// anchored on `cursor` (an `episode_pid` from [`cursor_for`]).
///
/// The stepping arithmetic itself is the shared
/// [`select_episode`](crate::episode_selector::select_episode) — this
/// function only supplies the BBC-side policy around it: the cursor pid is
/// turned into a page index (a cursor outside this edition is no cursor),
/// and "next" on the newest episode becomes the
/// [`Selected::AskBeforeNewest`] offer instead of an out-of-range miss.
pub(crate) fn select_for(
    selector: &EpisodeSelector,
    cursor: Option<&str>,
    listing: &[Episode],
    today: chrono::NaiveDate,
) -> Selected {
    let cursor_index = cursor.and_then(|pid| listing.iter().position(|ep| ep.episode_pid == pid));

    if matches!(selector, EpisodeSelector::RelativeOrdinal(Direction::Next))
        && cursor_index == Some(0)
    {
        // Already the newest of the edition: offer the one before it, or
        // miss when the cursor is the edition's only item.
        return match listing.get(1) {
            Some(before) => Selected::AskBeforeNewest {
                before: before.clone(),
            },
            None => Selected::Miss(MissReason::OutOfRange),
        };
    }

    match select_episode(listing, selector, cursor_index, today) {
        Ok(episode) => Selected::Play(episode.clone()),
        Err(err) => Selected::Miss(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The listing entry shape the resolver produces; `heard` /
    /// `resume_from_s` matter to the caller, never to the stepping itself.
    fn episode(pid: &str, title: &str, heard: bool, resume_from_s: Option<f64>) -> Episode {
        Episode {
            episode_pid: pid.to_string(),
            title: title.to_string(),
            subtitle: None,
            description: None,
            published_at: None,
            duration_s: Some(1680.0),
            heard,
            resume_from_s,
            last_played_at: None,
        }
    }

    // ---- stepping 4.1: the cursor (design D2) ----

    const PROGRAMME_ID: &str = "b006qshd";

    fn played(pid: &str, at: Option<&str>) -> Episode {
        let mut ep = episode(pid, pid, at.is_some(), None);
        ep.last_played_at = at.map(str::to_string);
        ep
    }

    fn snapshot(
        state: &str,
        programme_id: Option<&str>,
        episode_pid: Option<&str>,
    ) -> PlaybackSnapshot {
        PlaybackSnapshot {
            state: Some(state.to_string()),
            programme_id: programme_id.map(str::to_string),
            episode_pid: episode_pid.map(str::to_string),
        }
    }

    // spec: episode-navigation/a-live-playing-episode-is-the-cursor-even-when-an-older-one-played-later
    #[test]
    fn cursor_prefers_the_playing_episode_of_this_programme() {
        let listing = vec![
            played("m003", Some("2026-09-11T09:00:00.000Z")),
            played("m001", None),
        ];
        let state = snapshot("playing", Some(PROGRAMME_ID), Some("m001"));

        assert_eq!(
            cursor_for(PROGRAMME_ID, Some(&state), &listing),
            Some("m001".to_string())
        );
    }

    #[test]
    fn cursor_treats_paused_like_playing() {
        let listing = vec![
            played("m003", Some("2026-09-11T09:00:00.000Z")),
            played("m001", None),
        ];
        let state = snapshot("paused", Some(PROGRAMME_ID), Some("m001"));

        assert_eq!(
            cursor_for(PROGRAMME_ID, Some(&state), &listing),
            Some("m001".to_string())
        );
    }

    #[test]
    fn cursor_ignores_a_playing_item_of_another_programme() {
        let listing = vec![
            played("m003", Some("2026-09-11T09:00:00.000Z")),
            played("m001", None),
        ];
        let state = snapshot("playing", Some("b006qykl"), Some("zzz999"));

        assert_eq!(
            cursor_for(PROGRAMME_ID, Some(&state), &listing),
            Some("m003".to_string())
        );
    }

    #[test]
    fn cursor_ignores_a_stopped_state_of_this_programme() {
        let listing = vec![
            played("m003", Some("2026-09-11T09:00:00.000Z")),
            played("m001", None),
        ];
        let state = snapshot("idle", Some(PROGRAMME_ID), Some("m001"));

        assert_eq!(
            cursor_for(PROGRAMME_ID, Some(&state), &listing),
            Some("m003".to_string())
        );
    }

    // spec: episode-navigation/the-cursor-survives-finishing-the-episode
    #[test]
    fn cursor_falls_back_to_the_greatest_last_played_at() {
        let listing = vec![
            played("m005", None),
            played("m004", Some("2026-09-01T08:00:00.000Z")),
            played("m003", Some("2026-09-11T09:00:00.000Z")),
            played("m002", Some("2026-09-07T20:30:00.000Z")),
        ];

        assert_eq!(
            cursor_for(PROGRAMME_ID, None, &listing),
            Some("m003".to_string())
        );
    }

    #[test]
    fn cursor_is_none_when_nothing_was_ever_played() {
        let listing = vec![played("m003", None), played("m002", None)];

        assert_eq!(cursor_for(PROGRAMME_ID, None, &listing), None);
        assert_eq!(
            cursor_for(PROGRAMME_ID, Some(&snapshot("idle", None, None)), &listing),
            None
        );
    }

    #[test]
    fn cursor_ignores_an_unparsable_last_played_at() {
        let listing = vec![
            played("m003", Some("whenever")),
            played("m002", Some("2026-09-07T20:30:00.000Z")),
        ];

        assert_eq!(
            cursor_for(PROGRAMME_ID, None, &listing),
            Some("m002".to_string())
        );
    }

    // ---- stepping 4.2: select_for (design D2/D3/D8) ----

    fn dated(pid: &str, published_at: Option<&str>) -> Episode {
        let mut ep = episode(pid, pid, false, None);
        ep.published_at = published_at.map(str::to_string);
        ep
    }

    fn today() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 9, 16).unwrap()
    }

    fn prev() -> EpisodeSelector {
        EpisodeSelector::RelativeOrdinal(Direction::Prev)
    }

    fn next() -> EpisodeSelector {
        EpisodeSelector::RelativeOrdinal(Direction::Next)
    }

    fn played_pid(selected: &Selected) -> &str {
        match selected {
            Selected::Play(ep) => &ep.episode_pid,
            other => panic!("expected Play, got {other:?}"),
        }
    }

    #[test]
    fn previous_plays_the_older_neighbour_of_the_cursor() {
        let listing = vec![
            episode("m005", "E5", false, None),
            episode("m004", "E4", false, None),
            episode("m003", "E3", false, None),
        ];

        let selected = select_for(&prev(), Some("m004"), &listing, today());

        assert_eq!(played_pid(&selected), "m003");
    }

    // spec: episode-navigation/a-live-playing-episode-is-the-cursor-even-when-an-older-one-played-later
    #[test]
    fn next_plays_the_newer_neighbour_of_the_cursor() {
        let listing = vec![
            episode("m005", "E5", false, None),
            episode("m004", "E4", false, None),
            episode("m003", "E3", false, None),
        ];

        let selected = select_for(&next(), Some("m003"), &listing, today());

        assert_eq!(played_pid(&selected), "m004");
    }

    #[test]
    fn stepping_does_not_skip_a_heard_neighbour() {
        let listing = vec![
            episode("m005", "E5", true, None),
            episode("m004", "E4", true, Some(840.0)),
        ];

        let selected = select_for(&prev(), Some("m005"), &listing, today());

        match &selected {
            Selected::Play(ep) => {
                assert_eq!(ep.episode_pid, "m004");
                assert!(ep.heard, "the heard neighbour is the one selected");
            }
            other => panic!("expected Play, got {other:?}"),
        }
    }

    #[test]
    fn stepping_off_the_older_end_is_a_miss() {
        let listing = vec![
            episode("m005", "E5", false, None),
            episode("m004", "E4", false, None),
        ];

        assert_eq!(
            select_for(&prev(), Some("m004"), &listing, today()),
            Selected::Miss(MissReason::OutOfRange)
        );
    }

    #[test]
    fn no_cursor_is_a_nothing_playing_miss() {
        let listing = vec![
            episode("m005", "E5", false, None),
            episode("m004", "E4", false, None),
        ];

        assert_eq!(
            select_for(&prev(), None, &listing, today()),
            Selected::Miss(MissReason::NothingPlaying)
        );
        // A cursor that is not in this edition's listing is no cursor either.
        assert_eq!(
            select_for(&next(), Some("w3ct0001"), &listing, today()),
            Selected::Miss(MissReason::NothingPlaying)
        );
    }

    // spec: episode-navigation/yes-plays-the-one-before
    #[test]
    fn next_on_the_newest_asks_about_the_one_before() {
        let listing = vec![
            episode("m005", "E5", false, None),
            episode("m004", "E4", false, None),
        ];

        match select_for(&next(), Some("m005"), &listing, today()) {
            Selected::AskBeforeNewest { before } => assert_eq!(before.episode_pid, "m004"),
            other => panic!("expected AskBeforeNewest, got {other:?}"),
        }
    }

    #[test]
    fn next_on_the_only_edition_item_is_a_miss() {
        let listing = vec![episode("m005", "E5", false, None)];

        assert_eq!(
            select_for(&next(), Some("m005"), &listing, today()),
            Selected::Miss(MissReason::OutOfRange)
        );
    }

    // spec: episode-navigation/last-saturday-s-picks-the-episode-published-on-or-before-that-saturday
    #[test]
    fn a_relative_date_picks_the_nearest_episode_on_or_before_it() {
        let listing = vec![
            dated("m005", Some("2026-09-15T09:00:00.000Z")),
            dated("m004", Some("2026-09-12T09:00:00.000Z")),
            dated("m003", Some("2026-09-05T09:00:00.000Z")),
        ];

        // "last saturday" from Wednesday 2026-09-16 is 2026-09-12.
        let selected = select_for(
            &EpisodeSelector::RelativeDate("last saturday".to_string()),
            Some("m005"),
            &listing,
            today(),
        );
        assert_eq!(played_pid(&selected), "m004");

        // "yesterday" (2026-09-15) lands on the episode published that day.
        let selected = select_for(
            &EpisodeSelector::RelativeDate("yesterday".to_string()),
            None,
            &listing,
            today(),
        );
        assert_eq!(played_pid(&selected), "m005");
    }

    #[test]
    fn a_date_older_than_the_listing_is_a_miss() {
        let listing = vec![
            dated("m005", Some("2026-09-15T09:00:00.000Z")),
            dated("m004", Some("2026-09-12T09:00:00.000Z")),
        ];

        assert_eq!(
            select_for(
                &EpisodeSelector::RelativeDate("last week".to_string()),
                Some("m005"),
                &listing,
                today(),
            ),
            Selected::Miss(MissReason::NoEpisodeOnOrBeforeDate)
        );
    }

    #[test]
    fn latest_plays_the_newest_edition_item() {
        let listing = vec![
            episode("m005", "E5", true, None),
            episode("m004", "E4", false, None),
        ];

        let selected = select_for(
            &EpisodeSelector::AbsoluteOrdinal(1),
            None,
            &listing,
            today(),
        );

        assert_eq!(played_pid(&selected), "m005");
    }

    #[test]
    fn miss_reasons_have_the_logged_names() {
        assert_eq!(MissReason::NothingPlaying.as_str(), "nothing_playing");
        assert_eq!(MissReason::OutOfRange.as_str(), "out_of_range");
        assert_eq!(
            MissReason::NoEpisodeOnOrBeforeDate.as_str(),
            "no_episode_on_or_before_date"
        );
        assert_eq!(MissReason::NoTopicMatch.as_str(), "no_topic_match");
        assert_eq!(
            MissReason::AmbiguousTopic {
                phrase: "brexit".to_string(),
                titles: vec!["Brexit borders".to_string()],
            }
            .as_str(),
            "ambiguous_topic"
        );
    }
}

#[cfg(test)]
#[path = "episode_step_yesterday_tests.rs"]
mod episode_step_yesterday_tests;
