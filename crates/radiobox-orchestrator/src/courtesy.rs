//! Courtesy-phrase recognition.
//!
//! A turn whose whole utterance is a courtesy phrase ("thank you",
//! "thanks jarvis") is not a command: it used to run the aggregator, pick
//! no tool, and end on the spoken no-route apology ~3.5 s later
//! (`.scratch/archive/courtesy-phrase-turns/01-thank-you-turns-get-an-error.md`,
//! prod turn `5806a4d7…` 2026-09-19). This module is the single source of
//! truth for what counts as one, shared by the `courtesy` skill's claim
//! (outside a follow-up window) and the follow-up pre-check (inside one).
//!
//! Matching is EXACT against a small closed set after normalisation — never
//! a substring or prefix test, so "thank you, play radio 4" is a normal
//! command turn.

/// The closed courtesy set, normalised (lowercase, no punctuation).
const COURTESY_PHRASES: &[&str] = &[
    "thank you",
    "thanks",
    "thank you very much",
    "thanks very much",
    "cheers",
    "ta",
];

/// Normalise like `follow_up::normalize`: lowercased, punctuation removed
/// (including interior, so contractions stay one word), whitespace
/// collapsed.
fn normalize(text: &str) -> String {
    let cleaned: String = text
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Strip one optional leading and/or trailing wake-name token, so the
/// bare `/listen` (non-wakeword) source — where the wake-phrase strip is
/// bypassed — sees the same phrase the wakeword path does.
fn strip_address_token(norm: &str) -> &str {
    const ADDRESS: &str = "jarvis";
    let mut s = norm;
    if let Some(rest) = s.strip_prefix(ADDRESS) {
        if rest.is_empty() || rest.starts_with(' ') {
            s = rest.trim_start();
        }
    }
    if let Some(head) = s.strip_suffix(ADDRESS) {
        if head.is_empty() || head.ends_with(' ') {
            s = head.trim_end();
        }
    }
    s
}

/// Is this whole utterance a bare courtesy phrase?
pub fn is_courtesy_phrase(text: &str) -> bool {
    let norm = normalize(text);
    let core = strip_address_token(&norm);
    COURTESY_PHRASES.contains(&core)
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: speech-understanding/a-bare-thank-you-is-silent-and-error-free
    #[test]
    fn bare_courtesy_phrases_match() {
        for phrase in [
            "thank you",
            "Thank you.",
            "thanks",
            "Thanks!",
            "thank you very much",
            "cheers",
            "Ta.",
        ] {
            assert!(is_courtesy_phrase(phrase), "{phrase:?} should be courtesy");
        }
    }

    #[test]
    fn optional_address_token_is_ignored_on_either_side() {
        assert!(is_courtesy_phrase("thank you, jarvis"));
        assert!(is_courtesy_phrase("thanks jarvis"));
        assert!(is_courtesy_phrase("jarvis, thank you"));
    }

    #[test]
    fn a_courtesy_prefix_on_a_real_command_is_not_courtesy() {
        // The whole utterance must BE the phrase — no substring/prefix match.
        assert!(!is_courtesy_phrase("thank you, play radio 4"));
        assert!(!is_courtesy_phrase("thanks, what's the weather"));
        assert!(!is_courtesy_phrase("play thank you by dido"));
    }

    #[test]
    fn negated_courtesy_is_not_a_courtesy_phrase() {
        // "no thank you" / "no thanks" are follow-up-window dismissals and
        // keep that meaning — the courtesy set must not swallow them.
        assert!(!is_courtesy_phrase("no thank you"));
        assert!(!is_courtesy_phrase("no thanks"));
    }

    #[test]
    fn unrelated_utterances_do_not_match() {
        assert!(!is_courtesy_phrase("stop"));
        assert!(!is_courtesy_phrase("jarvis"));
        assert!(!is_courtesy_phrase(""));
    }
}
