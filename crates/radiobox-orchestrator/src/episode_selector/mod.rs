//! Provider-neutral episode selector: the spoken selector vocabulary
//! ("previous", "second", "yesterday") and the pure selection arithmetic
//! over a newest-first episode page.
//!
//! Lifted out of `spotify/episodes.rs` (`bbc-episode-stepping` design D1) so
//! the BBC on-demand path shares one classifier and one `select_episode`
//! rather than growing a second copy. `spotify/mod.rs` re-exports the same
//! names, so the Spotify skill and its wiremock tests are unchanged apart
//! from where the symbols live.
//!
//! - `date` — relative-date tokens ("yesterday", "Monday", "last week")
//!
//! Provider differences are parameters, not copies:
//!
//! - [`select_episode`] is generic over [`SelectableEpisode`], whose single
//!   method reports a [`DayPrecision`]. Spotify's `EpisodeMeta` maps its
//!   `release_date` plus precision onto it (coarse precision becoming
//!   [`SelectErr::CoarsePrecision`]); the resolver's `crate::resolve::Episode`
//!   maps `published_at` and never reports coarse.
//! - [`Numerals`] gates the tokens that are Spotify's alone: under
//!   [`Numerals::Reject`] a word ordinal or a bare number is `Unrecognised`,
//!   and the radio direction words `older` / `earlier` / `newer` are
//!   recognised — under [`Numerals::Accept`] it is the other way round, so
//!   Spotify's vocabulary is exactly what it was.

pub(crate) mod date;
mod resume;

use crate::spotify::EpisodeMeta;

/// Direction for a relative ordinal selector, relative to the
/// currently-playing episode in the newest-first page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    /// "previous" / "before" — the *older* neighbour (index +1, since the
    /// page is newest-first).
    Prev,
    /// "next" / "after" — the *newer* neighbour (index −1).
    Next,
}

/// A classified episode selector token. The scoped LLM extracts the raw
/// token into `StructuredQuery.episode`; this is the deterministic
/// orchestrator-side classification (no LLM in the selection path). See
/// `add-spotify-episode-selector` design D1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EpisodeSelector {
    /// "previous"/"before"/"next"/"after" — resolved against the playing
    /// cursor.
    RelativeOrdinal(Direction),
    /// "first"/"second"/.../"latest" or a bare number — 1-based index into
    /// the newest-first page.
    AbsoluteOrdinal(usize),
    /// A relative-date token ("yesterday", "Monday", "last week") to be
    /// resolved via [`parse_relative_date`](date::parse_relative_date).
    RelativeDate(String),
    /// A free-text topic phrase ("about card shuffles", "card shuffles")
    /// naming an episode by what it is about. Carried trimmed but
    /// otherwise verbatim — stripping the leading filler is the scorer's
    /// job (`bbc-episode-topic-and-list` design, "Scoring lives in the
    /// orchestrator"). Resolved by scoring against the listing, never by
    /// the positional arithmetic in [`select_episode`].
    Topic(String),
    /// A resume phrase ("where I left off", "carry on") — BBC vocabulary
    /// only. Plays the programme's cursor episode from its own resume
    /// point; with no cursor it is "no selector" (`bbc-resume-after-pause`
    /// 02). Never produced under [`Numerals::Accept`].
    Resume,
    /// Not a selector we understand — an empty/whitespace-only token, or a
    /// numeral on a vocabulary that rejects numerals. Caller treats as "no
    /// selector" (default latest).
    Unrecognised,
}

/// Why an episode selector resolved to no playable episode. Each variant
/// maps to a specific spoken response in the skill layer (design D5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectErr {
    /// Absolute ordinal past the end of the page, or a relative step off
    /// either end.
    OutOfRange,
    /// A relative-ordinal selector ("previous"/"next") with no playing
    /// cursor (nothing playing, or the playing item isn't in the page).
    NothingPlaying,
    /// Date selection on a show whose `release_date_precision` is coarser
    /// than `day` (month/year only).
    CoarsePrecision,
    /// No episode released on or before the target date.
    NoEpisodeOnOrBeforeDate,
    /// A [`EpisodeSelector::Topic`] reached the positional selector.
    /// Topic selection is decided by the scorer over the listing's text,
    /// not by position, so [`select_episode`] refuses rather than handing
    /// back the newest episode.
    TopicNotPositional,
}

/// Which provider's selector vocabulary to classify against. Named for
/// its main axis — whether numeric ordinals ("first", "second", a bare
/// `3`) select by position — but it also gates the radio-only direction
/// words "older"/"earlier"/"newer", which `Reject` (BBC) admits and
/// `Accept` (Spotify, whose spec enumerates its direction words
/// exhaustively) does not. Spotify's spec names the numerals
/// ([`Numerals::Accept`]); the BBC on-demand path does not, because a
/// spoken number after a programme title is far more often part of the
/// title than a position in a listing ([`Numerals::Reject`] — such a token
/// classifies as [`EpisodeSelector::Unrecognised`], i.e. "no selector").
/// Design D1 of `bbc-episode-stepping`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Numerals {
    /// Word ordinals and bare numbers select by 1-based position.
    Accept,
    /// Word ordinals and bare numbers are not selectors.
    Reject,
}

/// Map a word-number ("first".."tenth") to its 1-based ordinal.
fn word_ordinal(word: &str) -> Option<usize> {
    Some(match word {
        "first" => 1,
        "second" => 2,
        "third" => 3,
        "fourth" => 4,
        "fifth" => 5,
        "sixth" => 6,
        "seventh" => 7,
        "eighth" => 8,
        "ninth" => 9,
        "tenth" => 10,
        _ => return None,
    })
}

/// Classify a raw selector token deterministically. Order: relative
/// ordinals → "latest"/word-number/bare-number absolute ordinals (only
/// when `numerals` is [`Numerals::Accept`]) → relative-date forms →
/// `Unrecognised`. Case-insensitive; trims surrounding whitespace.
pub(crate) fn classify_episode_selector(token: &str, numerals: Numerals) -> EpisodeSelector {
    let t = token.trim().to_ascii_lowercase();
    match t.as_str() {
        "previous" | "before" => return EpisodeSelector::RelativeOrdinal(Direction::Prev),
        "next" | "after" => return EpisodeSelector::RelativeOrdinal(Direction::Next),
        // "older"/"earlier"/"newer" are the radio wording, admitted on the
        // BBC vocabulary only. Spotify's live spec enumerates its four
        // direction words exhaustively and this change's Non-Goals forbid
        // changing what Spotify plays for any utterance, so under `Accept`
        // they stay `Unrecognised` — i.e. "no selector" → latest episode,
        // exactly as before the lift (design D1, amended).
        "older" | "earlier" if numerals == Numerals::Reject => {
            return EpisodeSelector::RelativeOrdinal(Direction::Prev)
        }
        "newer" if numerals == Numerals::Reject => {
            return EpisodeSelector::RelativeOrdinal(Direction::Next)
        }
        // "latest"/"newest" name position 0 → 1-based ordinal 1.
        "latest" | "newest" => return EpisodeSelector::AbsoluteOrdinal(1),
        _ => {}
    }
    if numerals == Numerals::Accept {
        if let Some(n) = word_ordinal(&t) {
            return EpisodeSelector::AbsoluteOrdinal(n);
        }
        if let Ok(n) = t.parse::<usize>() {
            if n >= 1 {
                return EpisodeSelector::AbsoluteOrdinal(n);
            }
            return EpisodeSelector::Unrecognised;
        }
    } else if word_ordinal(&t).is_some() || t.parse::<usize>().is_ok() {
        // Numerals are not this provider's vocabulary — and a number is
        // never a date token, so stop here rather than fall through.
        return EpisodeSelector::Unrecognised;
    }
    if numerals == Numerals::Reject && resume::is_resume_phrase(&t) {
        return EpisodeSelector::Resume;
    }
    if date::is_relative_date_token(&t) {
        return EpisodeSelector::RelativeDate(t);
    }
    // Anything else non-empty names an episode by what it is about. Empty
    // after trimming is "no selector", never a topic.
    let phrase = token.trim();
    if phrase.is_empty() {
        return EpisodeSelector::Unrecognised;
    }
    EpisodeSelector::Topic(phrase.to_string())
}

/// True iff `precision` is coarser than day precision (month/year). `None`
/// precision is treated as fine enough — Spotify reports a full
/// `YYYY-MM-DD` `release_date` for day-precision episodes regardless.
fn precision_coarser_than_day(precision: Option<&str>) -> bool {
    matches!(precision, Some("month") | Some("year"))
}

/// How precisely a provider dates one episode (design D1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DayPrecision {
    /// A full calendar date — usable for on-or-before date selection.
    Day(chrono::NaiveDate),
    /// The provider only knows the month or the year. One such entry
    /// degrades the whole page's date path to [`SelectErr::CoarsePrecision`].
    Coarse,
    /// This entry carries no usable date. It is skipped by the date scan
    /// (never matched), but does not spoil the page for the others.
    Unknown,
}

/// A provider's episode, as far as the shared selector needs to see it.
/// Implemented for Spotify's `EpisodeMeta` and the resolver's
/// `resolve::Episode` (design D1).
pub(crate) trait SelectableEpisode {
    /// The episode's release/publication day, at the precision the
    /// provider actually reports.
    fn release_day(&self) -> DayPrecision;
}

impl SelectableEpisode for EpisodeMeta {
    fn release_day(&self) -> DayPrecision {
        if precision_coarser_than_day(self.release_date_precision.as_deref()) {
            return DayPrecision::Coarse;
        }
        match self.release_date.as_deref().and_then(parse_release_date) {
            Some(d) => DayPrecision::Day(d),
            None => DayPrecision::Unknown,
        }
    }
}

impl SelectableEpisode for crate::resolve::Episode {
    fn release_day(&self) -> DayPrecision {
        // The resolver's listing is RSS-derived: an entry either has an
        // RFC 3339 `published_at` (full day precision) or none at all —
        // there is no month/year precision to report.
        match self.published_at.as_deref().and_then(parse_published_at) {
            Some(d) => DayPrecision::Day(d),
            None => DayPrecision::Unknown,
        }
    }
}

/// Select an episode from a newest-first `list` given a classified
/// `selector`, the optional `playing_index` (the page index of the
/// currently-playing episode, read only on the relative-ordinal path),
/// and `today` (for relative-date resolution). Pure — all I/O is done by
/// the caller. See `add-spotify-episode-selector` tasks 3.1–3.3.
pub(crate) fn select_episode<'a, E: SelectableEpisode>(
    list: &'a [E],
    selector: &EpisodeSelector,
    playing_index: Option<usize>,
    today: chrono::NaiveDate,
) -> Result<&'a E, SelectErr> {
    match selector {
        EpisodeSelector::RelativeOrdinal(dir) => {
            let idx = playing_index.ok_or(SelectErr::NothingPlaying)?;
            let target = match dir {
                // newest-first: older neighbour is +1, newer is −1.
                Direction::Prev => idx + 1,
                Direction::Next => idx.checked_sub(1).ok_or(SelectErr::OutOfRange)?,
            };
            list.get(target).ok_or(SelectErr::OutOfRange)
        }
        EpisodeSelector::AbsoluteOrdinal(n) => {
            let idx = n.checked_sub(1).ok_or(SelectErr::OutOfRange)?;
            list.get(idx).ok_or(SelectErr::OutOfRange)
        }
        EpisodeSelector::RelativeDate(token) => {
            // A single coarse-precision episode degrades the whole date
            // path to an honest error rather than a wrong guess (D4).
            if list.iter().any(|e| e.release_day() == DayPrecision::Coarse) {
                return Err(SelectErr::CoarsePrecision);
            }
            let target = date::parse_relative_date(token, today)
                .ok_or(SelectErr::NoEpisodeOnOrBeforeDate)?;
            // Newest-first: the first episode whose release day is on or
            // before the target is the nearest on-or-before. Entries with
            // no usable date are skipped rather than matched.
            list.iter()
                .find(|e| match e.release_day() {
                    DayPrecision::Day(d) => d <= target,
                    DayPrecision::Coarse | DayPrecision::Unknown => false,
                })
                .ok_or(SelectErr::NoEpisodeOnOrBeforeDate)
        }
        // A topic phrase is decided elsewhere — by the scorer over the
        // listing's title/subtitle/description — so refuse here rather
        // than silently picking the newest.
        // A resume phrase targets the cursor, decided by the planner — like
        // a topic it is never resolved positionally.
        EpisodeSelector::Topic(_) | EpisodeSelector::Resume => Err(SelectErr::TopicNotPositional),
        // Unrecognised never reaches here in production (the caller treats
        // it as "no selector" → default latest); fall back to the newest
        // episode rather than erroring, keeping the function total.
        EpisodeSelector::Unrecognised => list.first().ok_or(SelectErr::OutOfRange),
    }
}

/// Parse a Spotify day-precision `release_date` (`YYYY-MM-DD`) into a
/// `NaiveDate`. Returns `None` for coarser/garbled values (the
/// coarse-precision guard above already rejects month/year shows).
fn parse_release_date(raw: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()
}

/// Parse the resolver's RFC 3339 `published_at` down to its calendar date.
fn parse_published_at(raw: &str) -> Option<chrono::NaiveDate> {
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.date_naive())
}

#[cfg(test)]
mod tests {
    // ── classify_episode_selector unit tests (task 2.3) ─────────────────

    use super::{
        classify_episode_selector, select_episode, Direction, EpisodeMeta, EpisodeSelector,
        Numerals, SelectErr,
    };
    use chrono::NaiveDate;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn classify_relative_ordinals() {
        assert_eq!(
            classify_episode_selector("previous", Numerals::Accept),
            EpisodeSelector::RelativeOrdinal(Direction::Prev)
        );
        assert_eq!(
            classify_episode_selector("before", Numerals::Accept),
            EpisodeSelector::RelativeOrdinal(Direction::Prev)
        );
        assert_eq!(
            classify_episode_selector("Next", Numerals::Accept),
            EpisodeSelector::RelativeOrdinal(Direction::Next)
        );
        assert_eq!(
            classify_episode_selector("after", Numerals::Accept),
            EpisodeSelector::RelativeOrdinal(Direction::Next)
        );
    }

    #[test]
    fn classify_absolute_ordinals_word_and_digit() {
        assert_eq!(
            classify_episode_selector("first", Numerals::Accept),
            EpisodeSelector::AbsoluteOrdinal(1)
        );
        assert_eq!(
            classify_episode_selector("second", Numerals::Accept),
            EpisodeSelector::AbsoluteOrdinal(2)
        );
        assert_eq!(
            classify_episode_selector("tenth", Numerals::Accept),
            EpisodeSelector::AbsoluteOrdinal(10)
        );
        // "latest"/"newest" name position 0 → ordinal 1.
        assert_eq!(
            classify_episode_selector("latest", Numerals::Accept),
            EpisodeSelector::AbsoluteOrdinal(1)
        );
        // bare number
        assert_eq!(
            classify_episode_selector("5", Numerals::Accept),
            EpisodeSelector::AbsoluteOrdinal(5)
        );
    }

    #[test]
    fn classify_numerals_rejected_for_bbc_accepted_for_spotify() {
        // BBC (Numerals::Reject): a bare number or a word ordinal is not a
        // selector at all — "no selector" → the default latest path.
        for token in ["3", "second", "first"] {
            assert_eq!(
                classify_episode_selector(token, Numerals::Reject),
                EpisodeSelector::Unrecognised,
                "{token} must not be a BBC selector"
            );
        }
        // Spotify (Numerals::Accept) is unchanged.
        assert_eq!(
            classify_episode_selector("3", Numerals::Accept),
            EpisodeSelector::AbsoluteOrdinal(3)
        );
        assert_eq!(
            classify_episode_selector("second", Numerals::Accept),
            EpisodeSelector::AbsoluteOrdinal(2)
        );
        assert_eq!(
            classify_episode_selector("first", Numerals::Accept),
            EpisodeSelector::AbsoluteOrdinal(1)
        );
    }

    #[test]
    fn classify_radio_direction_words_on_the_bbc_vocabulary() {
        for token in ["older", "earlier", "Older"] {
            assert_eq!(
                classify_episode_selector(token, Numerals::Reject),
                EpisodeSelector::RelativeOrdinal(Direction::Prev),
                "{token}"
            );
        }
        assert_eq!(
            classify_episode_selector("newer", Numerals::Reject),
            EpisodeSelector::RelativeOrdinal(Direction::Next)
        );
    }

    /// The radio wording must NOT widen Spotify's selector vocabulary: its
    /// live spec enumerates "previous"/"before"/"next"/"after"
    /// exhaustively, and this change's proposal lists "any change to what
    /// Spotify plays for any utterance" as a Non-Goal. Under
    /// `Numerals::Accept` these tokens are no direction word; since
    /// `bbc-episode-topic-and-list` they classify as `Topic`, which the
    /// Spotify skill maps onto its existing unrecognised path → "no
    /// selector" → latest episode (asserted end-to-end by
    /// `spotify::episodes` `pick_older_is_not_a_spotify_selector_and_plays_latest`).
    #[test]
    fn classify_radio_direction_words_are_not_spotify_selectors() {
        for token in ["older", "earlier", "Older", "newer"] {
            assert_eq!(
                classify_episode_selector(token, Numerals::Accept),
                EpisodeSelector::Topic(token.to_string()),
                "{token}"
            );
        }
    }

    #[test]
    fn classify_core_direction_words_on_both_providers() {
        for numerals in [Numerals::Accept, Numerals::Reject] {
            for token in ["previous", "before"] {
                assert_eq!(
                    classify_episode_selector(token, numerals),
                    EpisodeSelector::RelativeOrdinal(Direction::Prev),
                    "{token} / {numerals:?}"
                );
            }
            for token in ["next", "after"] {
                assert_eq!(
                    classify_episode_selector(token, numerals),
                    EpisodeSelector::RelativeOrdinal(Direction::Next),
                    "{token} / {numerals:?}"
                );
            }
            // "latest" stays an absolute ordinal on both providers.
            assert_eq!(
                classify_episode_selector("latest", numerals),
                EpisodeSelector::AbsoluteOrdinal(1),
                "latest / {numerals:?}"
            );
        }
    }

    #[test]
    fn classify_zero_is_unrecognised_and_filler_is_a_topic() {
        assert_eq!(
            classify_episode_selector("0", Numerals::Accept),
            EpisodeSelector::Unrecognised
        );
        // A non-numeric leftover is a topic phrase since
        // `bbc-episode-topic-and-list`; Spotify's caller still treats it
        // as "no selector".
        assert_eq!(
            classify_episode_selector("the", Numerals::Accept),
            EpisodeSelector::Topic("the".to_string())
        );
    }

    #[test]
    fn classify_date_tokens() {
        assert_eq!(
            classify_episode_selector("yesterday", Numerals::Accept),
            EpisodeSelector::RelativeDate("yesterday".into())
        );
        assert_eq!(
            classify_episode_selector("Monday", Numerals::Accept),
            EpisodeSelector::RelativeDate("monday".into())
        );
        assert_eq!(
            classify_episode_selector("last week", Numerals::Accept),
            EpisodeSelector::RelativeDate("last week".into())
        );
    }

    // ── select_episode table tests (tasks 2.3 + 3.4) ────────────────────

    fn ep(uri: &str, release_date: Option<&str>) -> EpisodeMeta {
        EpisodeMeta {
            uri: uri.into(),
            name: uri.into(),
            release_date: release_date.map(str::to_string),
            release_date_precision: release_date.map(|_| "day".to_string()),
        }
    }

    fn page() -> Vec<EpisodeMeta> {
        // Newest-first.
        vec![
            ep("spotify:episode:E5", Some("2026-05-30")),
            ep("spotify:episode:E4", Some("2026-05-28")),
            ep("spotify:episode:E3", Some("2026-05-25")),
            ep("spotify:episode:E2", Some("2026-05-20")),
            ep("spotify:episode:E1", Some("2026-05-10")),
        ]
    }

    #[test]
    fn previous_is_older_neighbour_plus_one() {
        // E4 playing at index 1 → "previous" = older = index 2 = E3.
        let list = page();
        let got = select_episode(
            &list,
            &EpisodeSelector::RelativeOrdinal(Direction::Prev),
            Some(1),
            day(2026, 5, 31),
        )
        .unwrap();
        assert_eq!(got.uri, "spotify:episode:E3");
    }

    #[test]
    fn next_is_newer_neighbour_minus_one() {
        // E4 playing at index 1 → "next" = newer = index 0 = E5.
        let list = page();
        let got = select_episode(
            &list,
            &EpisodeSelector::RelativeOrdinal(Direction::Next),
            Some(1),
            day(2026, 5, 31),
        )
        .unwrap();
        assert_eq!(got.uri, "spotify:episode:E5");
    }

    #[test]
    fn relative_ordinal_without_cursor_is_nothing_playing() {
        let list = page();
        let err = select_episode(
            &list,
            &EpisodeSelector::RelativeOrdinal(Direction::Prev),
            None,
            day(2026, 5, 31),
        )
        .unwrap_err();
        assert_eq!(err, SelectErr::NothingPlaying);
    }

    #[test]
    fn next_off_newest_end_is_out_of_range() {
        let list = page();
        // E5 playing at index 0 → "next" steps to -1 → OutOfRange.
        let err = select_episode(
            &list,
            &EpisodeSelector::RelativeOrdinal(Direction::Next),
            Some(0),
            day(2026, 5, 31),
        )
        .unwrap_err();
        assert_eq!(err, SelectErr::OutOfRange);
    }

    #[test]
    fn absolute_ordinal_indexes_one_based() {
        let list = page();
        let got = select_episode(
            &list,
            &EpisodeSelector::AbsoluteOrdinal(2),
            None,
            day(2026, 5, 31),
        )
        .unwrap();
        assert_eq!(got.uri, "spotify:episode:E4");
    }

    #[test]
    fn absolute_ordinal_over_range_is_out_of_range() {
        let list = page();
        let err = select_episode(
            &list,
            &EpisodeSelector::AbsoluteOrdinal(99),
            None,
            day(2026, 5, 31),
        )
        .unwrap_err();
        assert_eq!(err, SelectErr::OutOfRange);
    }

    #[test]
    fn relative_date_yesterday_nearest_on_or_before() {
        let list = page();
        // today 2026-05-31 → yesterday 2026-05-30 → E5 (released 05-30).
        let got = select_episode(
            &list,
            &EpisodeSelector::RelativeDate("yesterday".into()),
            None,
            day(2026, 5, 31),
        )
        .unwrap();
        assert_eq!(got.uri, "spotify:episode:E5");
    }

    // spec: spotify-playback/monday-selects-the-most-recent-past-monday-s-episode
    #[test]
    fn relative_date_picks_nearest_on_or_before_not_exact() {
        let list = page();
        // Monday from Sunday 2026-05-31 → 2026-05-25 → E3 (exact 05-25).
        let got = select_episode(
            &list,
            &EpisodeSelector::RelativeDate("monday".into()),
            None,
            day(2026, 5, 31),
        )
        .unwrap();
        assert_eq!(got.uri, "spotify:episode:E3");
    }

    #[test]
    fn relative_date_with_no_episode_on_or_before_errs() {
        let list = page();
        // target far in the past, before E1 (2026-05-10).
        let err = select_episode(
            &list,
            &EpisodeSelector::RelativeDate("yesterday".into()),
            None,
            day(2026, 5, 5),
        )
        .unwrap_err();
        assert_eq!(err, SelectErr::NoEpisodeOnOrBeforeDate);
    }

    // ── resolver `Episode` as a SelectableEpisode (task 2.3) ───────────

    fn res_ep(pid: &str, published_at: Option<&str>) -> crate::resolve::Episode {
        crate::resolve::Episode {
            episode_pid: pid.into(),
            title: pid.into(),
            subtitle: None,
            description: None,
            published_at: published_at.map(str::to_string),
            duration_s: None,
            heard: false,
            resume_from_s: None,
            last_played_at: None,
        }
    }

    #[test]
    fn resolver_episode_date_selects_nearest_on_or_before() {
        // Newest-first, RFC 3339 `published_at` → day precision.
        let list = vec![
            res_ep("m001", Some("2026-09-12T16:30:00Z")),
            res_ep("m002", Some("2026-09-10T16:30:00Z")),
            res_ep("m003", Some("2026-09-05T16:30:00Z")),
        ];
        // today 2026-09-12 → "yesterday" = 09-11 → nearest on-or-before is
        // m002 (09-10), not the 09-12 newest.
        let got = select_episode(
            &list,
            &EpisodeSelector::RelativeDate("yesterday".into()),
            None,
            day(2026, 9, 12),
        )
        .unwrap();
        assert_eq!(got.episode_pid, "m002");
    }

    #[test]
    fn resolver_episode_without_published_at_is_skipped_not_matched() {
        let list = vec![
            res_ep("m001", Some("2026-09-12T16:30:00Z")),
            // No publication date: must be skipped, never treated as a
            // match, and must not degrade the page to CoarsePrecision.
            res_ep("m002", None),
            res_ep("m003", Some("2026-09-10T16:30:00Z")),
        ];
        let got = select_episode(
            &list,
            &EpisodeSelector::RelativeDate("yesterday".into()),
            None,
            day(2026, 9, 12),
        )
        .expect("an undated entry must not error the page");
        assert_eq!(got.episode_pid, "m003");
    }

    #[test]
    fn resolver_episode_relative_ordinal_steps_the_same_way() {
        let list = vec![
            res_ep("m001", Some("2026-09-12T16:30:00Z")),
            res_ep("m002", Some("2026-09-10T16:30:00Z")),
        ];
        let got = select_episode(
            &list,
            &EpisodeSelector::RelativeOrdinal(Direction::Prev),
            Some(0),
            day(2026, 9, 12),
        )
        .unwrap();
        assert_eq!(got.episode_pid, "m002");
    }

    #[test]
    fn relative_date_coarse_precision_errs() {
        let mut list = page();
        list[0].release_date_precision = Some("month".into());
        let err = select_episode(
            &list,
            &EpisodeSelector::RelativeDate("yesterday".into()),
            None,
            day(2026, 5, 31),
        )
        .unwrap_err();
        assert_eq!(err, SelectErr::CoarsePrecision);
    }

    // ── Topic(String) classification (topic-and-list task 3.1) ──────────

    /// A non-empty token that matches no other class is a topic phrase,
    /// carried trimmed but otherwise verbatim — filler stripping is the
    /// scorer's job (task 3.2), so "about card shuffles" stays whole.
    // spec: episode-navigation/an-unrecognised-token-is-a-topic-phrase-not-a-plain-play
    #[test]
    fn classify_topic_phrase_on_the_bbc_vocabulary() {
        assert_eq!(
            classify_episode_selector("about card shuffles", Numerals::Reject),
            EpisodeSelector::Topic("about card shuffles".to_string())
        );
        assert_eq!(
            classify_episode_selector("  the one with the seagulls  ", Numerals::Reject),
            EpisodeSelector::Topic("the one with the seagulls".to_string())
        );
    }

    /// Numerals stay rejected on the BBC vocabulary: a bare number or a
    /// word ordinal must NOT be swept up as a topic phrase.
    #[test]
    fn classify_rejected_numerals_are_not_topics() {
        for token in ["3", "second", "first", "10"] {
            assert_eq!(
                classify_episode_selector(token, Numerals::Reject),
                EpisodeSelector::Unrecognised,
                "{token} must stay a non-selector under Numerals::Reject"
            );
        }
    }

    /// An empty / whitespace-only token is "no selector", never a topic.
    #[test]
    fn classify_blank_token_is_not_a_topic() {
        for numerals in [Numerals::Accept, Numerals::Reject] {
            for token in ["", "   ", "\t\n"] {
                assert_eq!(
                    classify_episode_selector(token, numerals),
                    EpisodeSelector::Unrecognised,
                    "{token:?}"
                );
            }
        }
    }

    /// Topic selection is decided by the scorer, not the positional
    /// arithmetic: `select_episode` must refuse rather than silently hand
    /// back the newest episode.
    #[test]
    fn select_topic_is_not_resolved_positionally() {
        let err = select_episode(
            &page(),
            &EpisodeSelector::Topic("card shuffles".into()),
            None,
            day(2026, 5, 31),
        )
        .unwrap_err();
        assert_eq!(err, SelectErr::TopicNotPositional);
    }
}
