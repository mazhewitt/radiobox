//! Closed-vocab stream table for the waste-collection skill, plus the
//! ambiguity rules that decide when a token is allowed to claim.
//!
//! Moved verbatim from the single-file skill; the table and its helpers
//! are the one place that knows how English/German household phrasings
//! map onto a [`Stream`].

use crate::waste_schedule::Stream;

/// Canonical vocab table — every supported phrasing → stream. Lowercase
/// keys; multi-word entries come first so longest-match wins.
/// Per `feedback_picker_corpus_actual_family_phrasings`: only the
/// variants the family actually uses, no synthetic synonyms.
///
/// **Token ambiguity rules:** tokens marked `unambiguous: true` claim
/// the skill on their own (combined with a `next/when` shape). Tokens
/// marked `unambiguous: false` only claim when an explicit collection
/// noun ("collection", "pickup", "abfuhr", "sammlung") is in the
/// utterance — they're too ambiguous to stand alone ("paper round",
/// "trash TV", "the leaves are falling", "lessons in bio").
pub(super) struct StreamToken {
    pub(super) token: &'static str,
    pub(super) stream: Stream,
    unambiguous: bool,
}

const fn st(token: &'static str, stream: Stream, unambiguous: bool) -> StreamToken {
    StreamToken {
        token,
        stream,
        unambiguous,
    }
}

static STREAM_TOKENS: &[StreamToken] = &[
    // Mr. Green brand-name tokens. Longest-match first so the table
    // doesn't accidentally absorb the trailing word ("green" alone
    // would be ambiguous with "green waste"). All Mr. Green tokens
    // are unambiguous because the brand name is unique.
    st("mister green", Stream::MrGreen, true),
    st("mr. green", Stream::MrGreen, true),
    st("mr green", Stream::MrGreen, true),
    // Multi-word entries first (longest-match wins).
    st("green waste", Stream::Gruengut, true),
    st("garden waste", Stream::Gruengut, true),
    st("christmas tree", Stream::Christbaum, true),
    st("bin day", Stream::Kehricht, true),
    // Karton — `cardboard` is unambiguous in conversational use.
    st("cardboard", Stream::Karton, true),
    st("karton", Stream::Karton, true),
    // Papier — `paper` is too ambiguous ("paper round", "paper towel");
    // needs an explicit collection noun.
    st("papier", Stream::Papier, true),
    st("paper", Stream::Papier, false),
    // Kehricht.
    st("kehricht", Stream::Kehricht, true),
    st("garbage", Stream::Kehricht, true),
    st("müll", Stream::Kehricht, true),
    st("muell", Stream::Kehricht, true),
    st("abfall", Stream::Kehricht, true),
    st("rubbish", Stream::Kehricht, false),
    st("trash", Stream::Kehricht, false),
    st("bins", Stream::Kehricht, false),
    // Grüngut.
    st("grüngut", Stream::Gruengut, true),
    st("gruengut", Stream::Gruengut, true),
    st("compost", Stream::Gruengut, true),
    st("bioabfall", Stream::Gruengut, true),
    // `bio` removed — too English-ambiguous (biology, biopic, biography).
    // Christbaum.
    st("christbaum", Stream::Christbaum, true),
    st("tannenbaum", Stream::Christbaum, true),
    // Laub. English "leaves"/"leaf" are too ambiguous; German is fine.
    st("laubabfuhr", Stream::Laub, true),
    st("laub", Stream::Laub, true),
    st("leaves", Stream::Laub, false),
    st("leaf", Stream::Laub, false),
    // Sonderabfall.
    st("sonderabfall", Stream::SonderabfallKuesnacht, true),
    st("hazardous", Stream::SonderabfallKuesnacht, false),
];

pub(super) fn match_token(fragment: &str) -> Option<&'static StreamToken> {
    let needle = fragment.to_lowercase();
    STREAM_TOKENS.iter().find(|st| needle.contains(st.token))
}

/// Match a stream from a normalised utterance fragment. Returns the
/// first table entry whose token appears in the fragment.
pub(crate) fn parse_stream(fragment: &str) -> Option<Stream> {
    match_token(fragment).map(|st| st.stream)
}

pub(super) fn utterance_has_collection_noun(n: &str) -> bool {
    n.contains("collection")
        || n.contains("pickup")
        || n.contains("pick up")
        // "Do they collect the paper bundles?" — `collect` is the verb
        // form. Also catches "collects", "collected".
        || n.contains("collect")
        || n.contains("abfuhr")
        || n.contains("sammlung")
        || n.contains("abholung")
}

/// "Trash day", "garbage day", "bin day", "rubbish day" — the British
/// family idiom for refuse-collection day. When an ambiguous stream
/// token is immediately followed by "day" in the utterance, treat it
/// as self-marking. Self-marking tokens like "bin day" are already
/// handled by being multi-word entries in the vocab; this catches the
/// "<single-token> day" variant.
pub(super) fn token_is_in_day_phrasing(token: &str, utterance: &str) -> bool {
    let pat = format!("{token} day");
    utterance.contains(&pat)
}

/// "Put the X out (tonight/tomorrow/...)" — the British family idiom
/// for "is it bin day soon". Anchored to "put" + (the/my/our) + token
/// + "out" so we don't over-match.
pub(super) fn utterance_has_put_out(token: &str, utterance: &str) -> bool {
    // Lowercased upstream by `normalise_utterance`. Articles vary, so
    // check the loose form "put …<token> out".
    if !utterance.contains("put") || !utterance.contains(" out") {
        return false;
    }
    if let Some(put_idx) = utterance.find("put") {
        if let Some(token_idx) = utterance[put_idx..].find(token) {
            let tail = &utterance[put_idx + token_idx + token.len()..];
            return tail.contains("out");
        }
    }
    false
}

/// "The rubbish needs to be on the street" / "garbage on the street"
/// — Küsnacht-family disposal phrasing. Tied to an explicit "on the
/// street" / "on the kerb" / "out tonight"-style locator so we don't
/// match generic "X is on the street" sentences.
pub(super) fn utterance_has_disposal_locator(utterance: &str) -> bool {
    utterance.contains("on the street")
        || utterance.contains("on the kerb")
        || utterance.contains("on the curb")
        || utterance.contains("at the kerb")
        || utterance.contains("at the curb")
        || utterance.contains("am strassenrand")
}

/// Resolve a stream from a fragment under the ambiguity rules: an
/// ambiguous token (`unambiguous: false`) only claims when the
/// surrounding utterance contains an explicit waste-collection noun,
/// the `<token> day` family idiom, or a disposal locator ("on the
/// street").
pub(super) fn resolve_stream_with_context(fragment: &str, utterance: &str) -> Option<Stream> {
    let tok = match_token(fragment)?;
    if tok.unambiguous
        || utterance_has_collection_noun(utterance)
        || token_is_in_day_phrasing(tok.token, utterance)
        || utterance_has_disposal_locator(utterance)
        || utterance_has_put_out(tok.token, utterance)
    {
        Some(tok.stream)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── parse_stream ──

    #[test]
    fn parse_stream_recognises_english() {
        assert_eq!(parse_stream("cardboard"), Some(Stream::Karton));
        assert_eq!(parse_stream("paper"), Some(Stream::Papier));
        assert_eq!(parse_stream("bin day"), Some(Stream::Kehricht));
        assert_eq!(parse_stream("green waste"), Some(Stream::Gruengut));
        assert_eq!(parse_stream("garden waste"), Some(Stream::Gruengut));
        assert_eq!(parse_stream("christmas tree"), Some(Stream::Christbaum));
        assert_eq!(parse_stream("leaves"), Some(Stream::Laub));
    }

    #[test]
    fn parse_stream_recognises_german() {
        assert_eq!(parse_stream("karton"), Some(Stream::Karton));
        assert_eq!(parse_stream("papier"), Some(Stream::Papier));
        assert_eq!(parse_stream("müll"), Some(Stream::Kehricht));
        assert_eq!(parse_stream("grüngut"), Some(Stream::Gruengut));
        assert_eq!(parse_stream("christbaum"), Some(Stream::Christbaum));
        assert_eq!(parse_stream("laub"), Some(Stream::Laub));
    }

    #[test]
    fn parse_stream_misses_unknown() {
        assert_eq!(parse_stream("weather"), None);
        assert_eq!(parse_stream("timer"), None);
        assert_eq!(parse_stream(""), None);
    }
}
