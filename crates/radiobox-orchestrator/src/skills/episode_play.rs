//! Heard-aware episode selection — the pure core of the `episode-navigation`
//! turn (`bbc-episode-navigation` tasks 4.2 / 4.4 / 4.5's encoding).
//!
//! Everything here is network-free and total: given a listing the resolver
//! already produced (newest-first, edition-filtered when an anchor was passed,
//! each item carrying the resolver's `heard` / `resume_from_s` memory flags),
//! decide what a plain "play X" does, and phrase what is spoken about it.
//!
//! The one rule the decision table exists to guarantee, and the reason a
//! "continue where you left off?" branch is nowhere in this file: **a newer
//! episode always wins over an older part-heard one**, and a part-heard
//! NEWEST episode resumes silently rather than asking.

use crate::resolve::Episode;

/// The resolver's own floor for a resume point (`resume_from_s` is absent
/// below it). Re-asserted here so the orchestrator never seeks to — or speaks
/// about — a trivial 90-second listen if an older resolver ever sends one.
pub(crate) const RESUME_FLOOR_S: f64 = 120.0;

/// What a plain "play <programme>" does, given the programme's listing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum EpisodePlayDecision {
    /// Play `episode_pid` (the newest of the edition), seeking to
    /// `resume_from_s` when it has one. No question.
    PlayLatest {
        episode_pid: String,
        title: String,
        resume_from_s: Option<u32>,
    },
    /// The newest episode has been heard: ask, offering `candidate` (the
    /// newest unheard episode of the listing). `latest` is what a "no" plays.
    Ask { candidate: Episode, latest: Episode },
    /// Every episode in the (edition-filtered) listing has been heard:
    /// announce that and play the latest anyway.
    PlayLatestAnnounced {
        episode_pid: String,
        title: String,
        resume_from_s: Option<u32>,
        announcement: Announcement,
    },
}

/// Which sentence a [`EpisodePlayDecision::PlayLatestAnnounced`] speaks.
///
/// Both play the heard latest episode; they differ in what is TRUE about why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Announcement {
    /// Every same-edition episode has been heard — we know there is nothing
    /// newer to offer.
    EverythingHeard,
    /// There may well be an unheard episode, but this turn cannot offer it:
    /// the channel has no dialogue window, or the offer listing failed. Never
    /// claim "you've heard everything" here — we do not know that.
    HeardButCannotOffer,
}

impl Announcement {
    pub(crate) fn sentence(self) -> &'static str {
        match self {
            Announcement::EverythingHeard => EVERYTHING_HEARD_SENTENCE,
            Announcement::HeardButCannotOffer => HEARD_BUT_CANNOT_OFFER,
        }
    }
}

/// The resume point to honour for an episode: the resolver's `resume_from_s`,
/// floored at [`RESUME_FLOOR_S`] and truncated to whole seconds.
pub(crate) fn resume_point(episode: &Episode) -> Option<u32> {
    episode
        .resume_from_s
        .filter(|s| *s >= RESUME_FLOOR_S)
        .map(|s| s as u32)
}

/// The decision table. `None` for an empty listing — the caller then plays
/// exactly as it would without this capability (fail open).
///
/// The listing is taken as given: ordering (newest-first) and edition
/// filtering are the resolver's job, so "the offer skips other editions" is a
/// property of the listing that was passed in, not of this function. The
/// caller re-fetches with `edition_of=<latest pid>` before trusting an
/// [`EpisodePlayDecision::Ask`].
pub(crate) fn decide_episode_play(listing: &[Episode]) -> Option<EpisodePlayDecision> {
    let latest = listing.first()?;

    if !latest.heard {
        // The whole "never ask about resuming" rule lives in this branch: an
        // unheard newest episode plays, whatever older part-heard episodes sit
        // below it in the listing, and they are not mentioned.
        return Some(EpisodePlayDecision::PlayLatest {
            episode_pid: latest.episode_pid.clone(),
            title: latest.title.clone(),
            resume_from_s: resume_point(latest),
        });
    }

    match listing[1..].iter().find(|e| !e.heard) {
        Some(candidate) => Some(EpisodePlayDecision::Ask {
            candidate: candidate.clone(),
            latest: latest.clone(),
        }),
        None => Some(EpisodePlayDecision::PlayLatestAnnounced {
            episode_pid: latest.episode_pid.clone(),
            title: latest.title.clone(),
            resume_from_s: resume_point(latest),
            announcement: Announcement::EverythingHeard,
        }),
    }
}

/// The spoken position suffix: "from 14 minutes in", "from 1 hour 5 minutes
/// in", "from 1 hour in", "from 2 hours 3 minutes in".
///
/// Minutes are floored — a confirmation that rounds up would name a position
/// the box is not about to play from. `None` below [`RESUME_FLOOR_S`]: the
/// resolver already applies that floor, and this guards a stale one.
pub(crate) fn resume_suffix(resume_from_s: u32) -> Option<String> {
    if (resume_from_s as f64) < RESUME_FLOOR_S {
        return None;
    }
    let total_minutes = resume_from_s / 60;
    let hours = total_minutes / 60;
    let minutes = total_minutes % 60;
    let body = match (hours, minutes) {
        (0, m) => format!("{m} minutes"),
        (h, 0) => format!("{h} {}", plural(h, "hour")),
        (h, m) => format!("{h} {} {m} {}", plural(h, "hour"), plural(m, "minute")),
    };
    Some(format!("from {body} in"))
}

fn plural(n: u32, word: &str) -> String {
    if n == 1 {
        word.to_string()
    } else {
        format!("{word}s")
    }
}

/// The spoken confirmation for a heard-aware play.
///
/// - `programme_label` — what the user asked for ("More or Less").
/// - `episode_title` — named ONLY when it is informative: when resuming, or
///   when the episode was the one just offered and accepted. A plain latest
///   play stays "Playing More or Less", byte-identical to today's
///   confirmation (and so still a canned-WAV hit).
/// - `announcement` — when `Some`, the sentence REPLACES "Playing <label>"
///   (both announcements already say what is about to play); a resume suffix
///   may still follow it, and the whole thing is closed with a full stop.
pub(crate) fn episode_confirmation(
    programme_label: &str,
    episode_title: Option<&str>,
    resume_from_s: Option<u32>,
    announcement: Option<&str>,
) -> String {
    // The announcement already says what is about to play, so it replaces
    // "Playing <label>" rather than preceding it (spec: speak the sentence and
    // play the newest episode) — only a resume suffix is appended.
    let mut s = String::new();
    if let Some(sentence) = announcement {
        s.push_str(sentence);
    } else {
        s.push_str("Playing ");
        s.push_str(programme_label);
        if let Some(title) = episode_title {
            s.push_str(", ");
            s.push_str(title);
        }
    }
    if let Some(suffix) = resume_from_s.and_then(resume_suffix) {
        s.push_str(", ");
        s.push_str(&suffix);
    }
    if announcement.is_some() {
        s.push('.');
    }
    s
}

/// Spoken when every same-edition episode in the listing has been heard.
pub(crate) const EVERYTHING_HEARD_SENTENCE: &str =
    "You've heard everything recent, playing the latest";

/// Spoken when the latest episode has been heard but this turn cannot offer an
/// alternative — no dialogue window, or the offer listing was unavailable. It
/// deliberately does NOT claim everything has been heard: we do not know that.
pub(crate) const HEARD_BUT_CANNOT_OFFER: &str =
    "You've already listened to the latest episode, playing it anyway";

/// Spoken when a recognised selector resolved no episode. Never a fall back to
/// the newest: a selector that missed is a refusal, and this wording says so
/// without pretending to know why (spec: "I couldn't find that episode.").
pub(crate) const EPISODE_NOT_FOUND: &str = "I couldn't find that episode.";

/// The question asked when "next" is applied to the newest episode of its
/// edition: there is nothing newer, so the only useful offer is the one before.
/// It names the episode because a "yes" is the whole answer — unlike the
/// unheard offer, a "no" here plays NOTHING, so the user must know what they
/// are accepting.
pub(crate) fn before_newest_prompt(title: &str) -> String {
    format!("That's the newest one. The one before is {title}, shall I play it?")
}

/// The question asked when a topic phrase matched several episodes (and,
/// from task 4.3, the spoken list). Read aloud, so the titles are joined as a
/// natural spoken list: "A, B, or C" for three, a bare "A or B" for two.
///
/// Unlike the one-candidate offers, this question has no yes/no reading — the
/// answer is one of the named titles (or an ordinal), which is why it ends
/// "Which one?" and why a dismissal plays nothing.
pub(crate) fn choose_prompt(titles: &[&str]) -> String {
    let spoken = spoken_titles(titles);
    let list = match spoken.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} or {b}"),
        [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
    };
    format!("I found a few. {list}. Which one?")
}

/// The spoken list (`bbc-episode-topic-and-list`, task 4.3).
///
/// Three wordings, one per arity, because the spec words them differently:
/// three or two are a CHOICE ("Which one?"), one is a yes/no OFFER ("Shall I
/// play it?") answered by the existing "yes" pre-check. The three-title form
/// keeps the Oxford comma the spec writes ("A, B, and C") — unlike
/// [`choose_prompt`], which joins with "or" because its candidates are
/// competing interpretations rather than a list.
pub(crate) fn list_prompt(titles: &[&str]) -> String {
    let spoken = spoken_titles(titles);
    match spoken.as_slice() {
        [one] => format!("The newest one you haven't heard is {one}. Shall I play it?"),
        _ => format!(
            "The newest ones you haven't heard are {}. Which one?",
            join_and(&spoken)
        ),
    }
}

/// The same titles as a STATEMENT, for a surface that cannot open a window:
/// naming them is still useful, asking "Which one?" with nowhere to answer is
/// not. The statement is also the TEXT reply on WhatsApp / `/say`, where there
/// is no TTS budget to fit, so the titles are NOT bounded here.
pub(crate) fn list_statement(titles: &[&str]) -> String {
    let full: Vec<String> = titles.iter().map(|t| t.to_string()).collect();
    match full.as_slice() {
        [one] => format!("The newest one you haven't heard is {one}."),
        _ => format!("The newest ones you haven't heard are {}.", join_and(&full)),
    }
}

fn join_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// How many words of a title are spoken.
///
/// Read aloud, a full BBC episode title is long: three of them took 8.2-10 s
/// of Piper and hit `RADIOBOX_TTS_TIMEOUT_SECS` (default 10 s), which cuts the
/// question off mid-sentence and leaves the household with a window they were
/// never asked to answer. The repo lesson is "TTS timeout bounds spoken
/// length", so the SPOKEN form is bounded here.
pub(crate) const MAX_SPOKEN_TITLE_WORDS: usize = 8;

/// The bounded, SPOKEN forms of a slice of titles that are read out together
/// as one question.
///
/// Three steps, each chosen so the words that tell the titles APART survive:
///
/// 1. A head shared by every title up to its first `:` ("WS More or Less: ",
///    "The Referendum by Numbers: ") is dropped — it carries no information
///    inside one list and would otherwise eat the whole word budget. A lone
///    title keeps its head.
/// 2. A question title is cut after its `?` ("Is every card shuffle unique?
///    And other questions" → "Is every card shuffle unique?"): the question
///    is the memorable part. No other clause boundary cuts — the tail after a
///    `:` or a dash is usually exactly what distinguishes two entries.
/// 3. At most [`MAX_SPOKEN_TITLE_WORDS`] words. No ellipsis: Piper would read
///    "..." aloud as "dot dot dot".
///
/// If two bounded forms still collide, both fall back to the plain word cap
/// of their (head-stripped) title so the user can at least hear a difference;
/// the ordinals ("the first one") always work regardless.
///
/// Only the spoken text is bounded. Follow-up candidate labels and ids keep
/// the complete title, because the follow-up decider matches the reply against
/// the full label.
fn spoken_titles(titles: &[&str]) -> Vec<String> {
    let bodies: Vec<&str> = strip_shared_head(titles);
    let mut spoken: Vec<String> = bodies
        .iter()
        .map(|b| cap_words(cut_after_question(b)))
        .collect();
    // Collision fallback: a pair that reads identically after the question
    // cut gets the plain word cap of the full body instead.
    for i in 0..spoken.len() {
        for j in (i + 1)..spoken.len() {
            if spoken[i].eq_ignore_ascii_case(&spoken[j]) {
                spoken[i] = cap_words(bodies[i]);
                spoken[j] = cap_words(bodies[j]);
            }
        }
    }
    spoken
}

/// Drop a `<head>:` prefix that every title (two or more) shares, comparing
/// the head case-insensitively. Returns the titles unchanged when there is
/// no shared head or stripping would leave any title empty.
fn strip_shared_head<'a>(titles: &[&'a str]) -> Vec<&'a str> {
    if titles.len() < 2 {
        return titles.to_vec();
    }
    let head_of = |t: &str| t.find(':').map(|at| t[..at].trim().to_ascii_lowercase());
    let first = match head_of(titles[0]) {
        Some(h) if !h.is_empty() => h,
        _ => return titles.to_vec(),
    };
    let all_share = titles
        .iter()
        .all(|t| head_of(t).as_deref() == Some(first.as_str()));
    if !all_share {
        return titles.to_vec();
    }
    let stripped: Vec<&str> = titles
        .iter()
        .map(|t| t[t.find(':').expect("checked") + 1..].trim())
        .collect();
    if stripped.iter().any(|s| s.is_empty()) {
        return titles.to_vec();
    }
    stripped
}

/// Keep a question title up to and including its first `?`.
fn cut_after_question(title: &str) -> &str {
    match title.find('?') {
        Some(at) => title[..=at].trim(),
        None => title.trim(),
    }
}

fn cap_words(text: &str) -> String {
    text.split_whitespace()
        .take(MAX_SPOKEN_TITLE_WORDS)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Spoken when every recent episode of the programme has been heard. No
/// window follows it: there is nothing to choose from.
pub(crate) const EVERYTHING_HEARD_PROMPT: &str = "You've heard everything recent.";

/// Spoken when the programme has no listing to draw from — a Tier 3 brand
/// resolution, or a listing the resolver could not supply.
pub(crate) const CANNOT_LIST_PROMPT: &str = "I can't list that programme's episodes.";

/// The question asked when the latest episode has already been heard.
pub(crate) const UNHEARD_OFFER_PROMPT: &str =
    "You've already listened to the latest episode. Would you like me to find one you haven't listened to?";

/// Encode an episode choice as a follow-up candidate id.
///
/// Charset matters: the production decider echoes the id back through
/// `follow_up::parse_decision`, which LOWERCASES the reply and stops the id at
/// the first character outside `[a-z0-9_-]`. So the separator is `-`, not `:`
/// — a `:`-separated id would come back truncated to `"episode"`, fail the
/// anti-hallucination check and discard every "yes". BBC programme ids and
/// episode pids are already lowercase alphanumeric.
pub(crate) fn encode_episode_candidate_id(programme_id: &str, episode_pid: &str) -> String {
    format!("episode-{programme_id}-{episode_pid}")
}

/// Inverse of [`encode_episode_candidate_id`]: `(programme_id, episode_pid)`.
pub(crate) fn parse_episode_candidate_id(id: &str) -> Option<(String, String)> {
    let rest = id.strip_prefix("episode-")?;
    let (programme_id, episode_pid) = rest.rsplit_once('-')?;
    if programme_id.is_empty() || episode_pid.is_empty() {
        return None;
    }
    Some((programme_id.to_string(), episode_pid.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A question title is spoken up to its `?`; the trailing clause goes.
    #[test]
    fn a_question_title_is_cut_after_its_question_mark() {
        assert_eq!(
            list_prompt(&[
                "Is every card shuffle unique? And other questions",
                "Bare minimum",
            ]),
            "The newest ones you haven't heard are Is every card shuffle unique? and Bare minimum. Which one?"
        );
        assert_eq!(
            choose_prompt(&["Counting seagulls? A statistical history", "Bare minimum"]),
            "I found a few. Counting seagulls? or Bare minimum. Which one?"
        );
    }

    /// A `:` or a dash is NOT a cut point: the tail is what tells two real
    /// feed entries apart ("WS More or Less: Coronavirus" vs "...: Coronavirus
    /// - The Numbers"). Instead a head every title shares is dropped.
    #[test]
    fn a_shared_colon_head_is_dropped_and_the_distinguishing_tail_kept() {
        assert_eq!(
            choose_prompt(&[
                "The Referendum by Numbers: Law",
                "The Referendum by Numbers: Regulation",
                "The Referendum by Numbers: Immigration",
            ]),
            "I found a few. Law, Regulation, or Immigration. Which one?"
        );
        assert_eq!(
            list_prompt(&[
                "WS More or Less: Coronavirus",
                "WS More or Less: Coronavirus - The Numbers",
            ]),
            "The newest ones you haven't heard are Coronavirus and Coronavirus - The Numbers. Which one?"
        );
        // Heads that differ are all kept: nothing is shared.
        assert_eq!(
            list_prompt(&["Bonus podcast: Norman Numbers", "Benefits v minimum wage: Which pays more?"]),
            "The newest ones you haven't heard are Bonus podcast: Norman Numbers and Benefits v minimum wage: Which pays more?. Which one?"
        );
        // A lone title keeps its head — there is nothing to share it with.
        assert_eq!(
            list_prompt(&["Seagulls: a statistical history"]),
            "The newest one you haven't heard is Seagulls: a statistical history. Shall I play it?"
        );
    }

    /// Titles that still read the same after the question cut fall back to
    /// the plain word cap so the listener can hear a difference.
    #[test]
    fn colliding_spoken_titles_fall_back_to_the_word_cap() {
        assert_eq!(
            choose_prompt(&["Who counts? Part one", "Who counts? Part two"]),
            "I found a few. Who counts? Part one or Who counts? Part two. Which one?"
        );
    }

    /// The word cap applies after the other steps.
    #[test]
    fn a_boundless_spoken_title_is_capped_at_eight_words() {
        let long = "one two three four five six seven eight nine ten";
        assert_eq!(
            list_prompt(&[long]),
            "The newest one you haven't heard is one two three four five six seven eight. Shall I play it?"
        );
        assert_eq!(
            choose_prompt(&[long, "short"]),
            "I found a few. one two three four five six seven eight or short. Which one?"
        );
    }

    /// Short titles are untouched, and the three-title Oxford-comma form is
    /// byte-identical to what it was before the bound.
    #[test]
    fn short_titles_are_spoken_unchanged() {
        assert_eq!(
            list_prompt(&["A", "B", "C"]),
            "The newest ones you haven't heard are A, B, and C. Which one?"
        );
        assert_eq!(
            choose_prompt(&["A", "B", "C"]),
            "I found a few. A, B, or C. Which one?"
        );
        assert_eq!(
            list_prompt(&["Bare minimum"]),
            "The newest one you haven't heard is Bare minimum. Shall I play it?"
        );
    }

    /// The statement is the TEXT reply on WhatsApp / `/say`: no TTS budget,
    /// so nothing is bounded or stripped.
    #[test]
    fn the_list_statement_keeps_full_titles_for_text_surfaces() {
        let long = "one two three four five six seven eight nine ten";
        assert_eq!(
            list_statement(&["Bonus podcast: Norman Numbers", long, "Is it unique? And more"]),
            format!("The newest ones you haven't heard are Bonus podcast: Norman Numbers, {long}, and Is it unique? And more.")
        );
        assert_eq!(
            list_statement(&["Seagulls: a statistical history"]),
            "The newest one you haven't heard is Seagulls: a statistical history."
        );
    }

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

    // ---- 4.2: the decision table, one test per spec scenario ----

    #[test]
    fn empty_listing_has_no_decision_so_the_caller_plays_as_today() {
        assert_eq!(decide_episode_play(&[]), None);
    }

    #[test]
    fn newest_unheard_plays_from_the_start() {
        let listing = vec![episode("m001", "Bare minimum", false, None)];
        assert_eq!(
            decide_episode_play(&listing),
            Some(EpisodePlayDecision::PlayLatest {
                episode_pid: "m001".to_string(),
                title: "Bare minimum".to_string(),
                resume_from_s: None,
            })
        );
    }

    #[test]
    fn newest_part_heard_over_the_floor_resumes() {
        let listing = vec![episode("m001", "Bare minimum", false, Some(840.0))];
        assert_eq!(
            decide_episode_play(&listing),
            Some(EpisodePlayDecision::PlayLatest {
                episode_pid: "m001".to_string(),
                title: "Bare minimum".to_string(),
                resume_from_s: Some(840),
            })
        );
    }

    // spec: episode-navigation/resume-position-under-the-floor-plays-from-the-start
    #[test]
    fn a_resume_point_under_the_floor_plays_from_the_start() {
        // Spec: "Resume position under the floor plays from the start".
        let listing = vec![episode("m001", "Bare minimum", false, Some(90.0))];
        assert_eq!(
            decide_episode_play(&listing),
            Some(EpisodePlayDecision::PlayLatest {
                episode_pid: "m001".to_string(),
                title: "Bare minimum".to_string(),
                resume_from_s: None,
            })
        );
    }

    // spec: episode-navigation/a-newer-episode-wins-over-an-older-part-heard-one
    #[test]
    fn a_newer_episode_wins_over_an_older_part_heard_one() {
        // The regression pin. The older episode must not be selected and must
        // not be carried anywhere the caller could mention it.
        let listing = vec![
            episode("m001", "Bare minimum", false, None),
            episode("m000", "Is every card shuffle unique?", false, Some(600.0)),
        ];
        assert_eq!(
            decide_episode_play(&listing),
            Some(EpisodePlayDecision::PlayLatest {
                episode_pid: "m001".to_string(),
                title: "Bare minimum".to_string(),
                resume_from_s: None,
            })
        );
    }

    #[test]
    fn heard_latest_with_an_unheard_below_it_asks() {
        let listing = vec![
            episode("m001", "Bare minimum", true, None),
            episode("m000", "Is every card shuffle unique?", false, None),
        ];
        assert_eq!(
            decide_episode_play(&listing),
            Some(EpisodePlayDecision::Ask {
                candidate: episode("m000", "Is every card shuffle unique?", false, None),
                latest: episode("m001", "Bare minimum", true, None),
            })
        );
    }

    // spec: episode-navigation/the-offer-skips-heard-items-and-other-editions
    #[test]
    fn the_offer_skips_heard_items_and_other_editions() {
        // Spec: "The offer skips heard items and other editions". The edition
        // filter is the resolver's (the caller re-fetches with `edition_of`),
        // so what this pins is the half that is ours: the first UNHEARD item
        // below the latest wins, not merely the second item.
        let listing = vec![
            episode("m002", "Bare minimum", true, None),
            episode("m001", "Second Radio 4", true, None),
            episode("m000", "Is every card shuffle unique?", false, None),
        ];
        let EpisodePlayDecision::Ask { candidate, .. } =
            decide_episode_play(&listing).expect("a decision")
        else {
            panic!("expected Ask");
        };
        assert_eq!(candidate.episode_pid, "m000");
    }

    // spec: episode-navigation/everything-recent-heard
    #[test]
    fn everything_heard_announces_and_plays_the_latest() {
        let listing = vec![
            episode("m001", "Bare minimum", true, None),
            episode("m000", "Is every card shuffle unique?", true, None),
        ];
        assert_eq!(
            decide_episode_play(&listing),
            Some(EpisodePlayDecision::PlayLatestAnnounced {
                episode_pid: "m001".to_string(),
                title: "Bare minimum".to_string(),
                resume_from_s: None,
                announcement: Announcement::EverythingHeard,
            })
        );
    }

    // ---- 4.4: the phrasing table ----

    #[test]
    fn resume_suffix_phrasing_table() {
        let rows = [
            (120, Some("from 2 minutes in")),
            (300, Some("from 5 minutes in")),
            (840, Some("from 14 minutes in")),
            // Floored, never rounded up: 899 s is 14 m 59 s.
            (899, Some("from 14 minutes in")),
            (3540, Some("from 59 minutes in")),
            (3600, Some("from 1 hour in")),
            (3900, Some("from 1 hour 5 minutes in")),
            (3660, Some("from 1 hour 1 minute in")),
            (7200, Some("from 2 hours in")),
            (7380, Some("from 2 hours 3 minutes in")),
            // Below the floor: no suffix at all.
            (119, None),
            (0, None),
        ];
        for (seconds, expected) in rows {
            assert_eq!(
                resume_suffix(seconds).as_deref(),
                expected,
                "resume_suffix({seconds})"
            );
        }
    }

    // spec: episode-navigation/newest-episode-unheard-plays-from-the-start
    // spec: episode-navigation/resume-position-under-the-floor-plays-from-the-start
    #[test]
    fn confirmation_phrasing_table() {
        // Plain latest play — byte-identical to today's confirmation.
        assert_eq!(
            episode_confirmation("More or Less", None, None, None),
            "Playing More or Less"
        );
        // Resuming: name the episode and the position.
        assert_eq!(
            episode_confirmation("More or Less", Some("Bare minimum"), Some(840), None),
            "Playing More or Less, Bare minimum, from 14 minutes in"
        );
        // An accepted offer names the episode but has no position.
        assert_eq!(
            episode_confirmation(
                "More or Less",
                Some("Is every card shuffle unique?"),
                None,
                None
            ),
            "Playing More or Less, Is every card shuffle unique?"
        );
        // An accepted offer that is itself part-heard.
        assert_eq!(
            episode_confirmation(
                "More or Less",
                Some("Is every card shuffle unique?"),
                Some(300),
                None
            ),
            "Playing More or Less, Is every card shuffle unique?, from 5 minutes in"
        );
        // Everything heard.
        assert_eq!(
            episode_confirmation("More or Less", None, None, Some(EVERYTHING_HEARD_SENTENCE)),
            "You've heard everything recent, playing the latest."
        );
        // The latest is heard but this turn cannot offer an alternative: say
        // so, never claim everything has been heard.
        assert_eq!(
            episode_confirmation("More or Less", None, None, Some(HEARD_BUT_CANNOT_OFFER)),
            "You've already listened to the latest episode, playing it anyway."
        );
        // …and with a resume point of its own.
        assert_eq!(
            episode_confirmation(
                "More or Less",
                None,
                Some(840),
                Some(HEARD_BUT_CANNOT_OFFER)
            ),
            "You've already listened to the latest episode, playing it anyway, from 14 minutes in."
        );
        // A sub-floor position never reaches the spoken form.
        assert_eq!(
            episode_confirmation("More or Less", None, Some(90), None),
            "Playing More or Less"
        );
    }

    // ---- 4.5: the candidate id encoding ----

    #[test]
    fn episode_candidate_ids_round_trip() {
        let id = encode_episode_candidate_id("b006qshd", "m0016abc");
        assert_eq!(id, "episode-b006qshd-m0016abc");
        assert_eq!(
            parse_episode_candidate_id(&id),
            Some(("b006qshd".to_string(), "m0016abc".to_string()))
        );
    }

    #[test]
    fn an_episode_candidate_id_survives_the_production_decider_parser() {
        // The constraint this encoding exists for: `follow_up::parse_decision`
        // lowercases the decider's reply and stops the id at the first
        // character outside [a-z0-9_-]. A `:`-separated id would come back as
        // "episode" and every "yes" would be discarded.
        let id = encode_episode_candidate_id("b006qshd", "m0016abc");
        let decision = crate::follow_up::parse_decision(&format!("answer:{id}"));
        assert_eq!(
            decision,
            Some(crate::follow_up::FollowUpDecision::Answer { candidate_id: id })
        );
    }

    #[test]
    fn a_programme_id_is_not_an_episode_candidate_id() {
        assert_eq!(parse_episode_candidate_id("b006qshd"), None);
        assert_eq!(parse_episode_candidate_id("episode-b006qshd"), None);
    }
}
