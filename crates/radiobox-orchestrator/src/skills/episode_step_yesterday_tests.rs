//! "yesterday" when nothing was published that day: the relative-date pick
//! falls back to the nearest earlier episode rather than missing.

use super::*;
use crate::episode_selector::{classify_episode_selector, Numerals};

fn dated(pid: &str, published_at: &str) -> Episode {
    Episode {
        episode_pid: pid.to_string(),
        title: pid.to_string(),
        subtitle: None,
        description: None,
        published_at: Some(published_at.to_string()),
        duration_s: Some(1680.0),
        heard: false,
        resume_from_s: None,
        last_played_at: None,
    }
}

// spec: episode-navigation/yesterday-with-no-episode-that-day-picks-the-one-before
#[test]
fn yesterday_with_no_episode_that_day_picks_the_one_before() {
    // Today is 2026-09-16; nothing was published on 2026-09-15, the
    // nearest episode on or before it is 2026-09-12.
    let today = chrono::NaiveDate::from_ymd_opt(2026, 9, 16).unwrap();
    let listing = vec![
        dated("m006", "2026-09-16T09:00:00.000Z"),
        dated("m004", "2026-09-12T09:00:00.000Z"),
        dated("m003", "2026-09-05T09:00:00.000Z"),
    ];

    // "play More or Less from yesterday" carries the selector "yesterday".
    let selector = classify_episode_selector("yesterday", Numerals::Accept);
    assert_eq!(selector, EpisodeSelector::RelativeDate("yesterday".into()));

    match select_for(&selector, None, &listing, today) {
        Selected::Play(ep) => assert_eq!(ep.episode_pid, "m004"),
        other => panic!("expected the 2026-09-12 episode to play, got {other:?}"),
    }
}
