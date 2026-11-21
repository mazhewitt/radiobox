//! The BBC resume-phrase selector class ("where I left off", "carry on")
//! — `bbc-resume-after-pause` 02, OpenSpec `episode-selector-resume-phrase`.

/// Whole-token resume phrases (after normalisation and one optional
/// leading `from`/`at`/`back`).
const RESUME_PHRASES: &[&str] = &[
    "where i left off",
    "where we left off",
    "where you left off",
    "where i left it",
    "where we left it",
    "where i stopped",
    "where we stopped",
    "where i was",
    "where we were",
    "where i paused it",
    "where i paused",
    "continue",
    "carry on",
    "resume",
];

/// True iff the (already lowercased) token is a resume phrase: punctuation
/// stripped, whitespace collapsed, one optional leading `from`/`at`/`back`
/// removed, then compared by equality — never by substring.
pub(super) fn is_resume_phrase(lowered: &str) -> bool {
    let cleaned: String = lowered
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let words = match words.split_first() {
        Some((first, rest)) if matches!(*first, "from" | "at" | "back") => rest,
        _ => &words[..],
    };
    let normalised = words.join(" ");
    RESUME_PHRASES.contains(&normalised.as_str())
}

#[cfg(test)]
mod tests {
    use super::super::{classify_episode_selector, EpisodeSelector, Numerals};

    /// `bbc-resume-after-pause` 02: a resume phrase is its own class on the
    /// BBC vocabulary, checked before the date and topic fallbacks.
    #[test]
    fn classify_resume_phrases_on_the_bbc_vocabulary() {
        for token in [
            "where i left off",
            "where we left off",
            "where you left off",
            "where i left it",
            "where we left it",
            "where i stopped",
            "where we stopped",
            "where i was",
            "where we were",
            "where i paused it",
            "where i paused",
            "continue",
            "carry on",
            "resume",
            "Where I left off.",
            "from where i left off",
            "  at   Where we left it ",
            "back where I was!",
            "Carry on.",
        ] {
            assert_eq!(
                classify_episode_selector(token, Numerals::Reject),
                EpisodeSelector::Resume,
                "{token:?}"
            );
        }
    }

    /// Whole-token equality only: a phrase merely containing a resume
    /// phrase stays a topic.
    #[test]
    fn classify_resume_phrase_inside_a_topic_stays_a_topic() {
        assert_eq!(
            classify_episode_selector("the one about where I was born", Numerals::Reject),
            EpisodeSelector::Topic("the one about where I was born".into())
        );
        assert_eq!(
            classify_episode_selector("from from where i left off", Numerals::Reject),
            EpisodeSelector::Topic("from from where i left off".into())
        );
    }

    /// Spotify (Numerals::Accept) is byte-identical: resume phrases stay
    /// the Topic class its skill already treats as "no selector".
    // spec: episode-navigation/spotify-is-unaffected-by-resume-phrases
    #[test]
    fn classify_resume_phrases_unchanged_for_spotify() {
        for token in [
            "where i left off",
            "Where I left off.",
            "continue",
            "resume",
        ] {
            assert_eq!(
                classify_episode_selector(token, Numerals::Accept),
                EpisodeSelector::Topic(token.trim().to_string()),
                "{token:?}"
            );
        }
    }
}
