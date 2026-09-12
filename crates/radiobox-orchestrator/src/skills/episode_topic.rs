//! Topic-phrase episode selection: pure scoring and the play/ask/miss decision.
//!
//! `bbc-episode-topic-and-list` D15 puts topic search in the orchestrator: the
//! resolver hands over the whole listing and this module decides, with no I/O,
//! no async, no `Config` and no LLM. The thresholds are `const` on purpose —
//! env knobs would make a threshold change invisible in review, and the table
//! in this file's tests is the record of what the numbers mean against the real
//! More or Less feed.

use crate::resolve::Episode;

/// A top score at or above this plays (or, with close runners-up, asks).
/// Below it, nothing matched well enough to act on.
pub const CONFIDENT: f32 = 0.6;

/// Runners-up within this much of the top score are "just as good", so the
/// turn asks instead of guessing.
pub const MARGIN: f32 = 0.15;

/// Field weights. Title is the thing people remember and quote; a subtitle is
/// nearly as good; a description is a whole segment list, so a hit there is
/// weaker evidence and (with `CONFIDENT` at 0.6) cannot on its own carry an
/// episode to a confident play.
const TITLE_WEIGHT: f32 = 1.0;
const SUBTITLE_WEIGHT: f32 = 0.8;
const DESCRIPTION_WEIGHT: f32 = 0.5;

/// The stop-word list of the resolver's canonical scorer
/// (`resolver/src/resolver/candidatePick.ts`), kept token-for-token so a phrase
/// normalises the same way on both sides of the boundary.
const STOP_WORDS: &[&str] = &[
    "the",
    "a",
    "an",
    "programme",
    "show",
    "podcast",
    "radio",
    "bbc",
    "series",
];

/// Leading filler the scoped extraction leaves on the phrase ("play the More or
/// Less **about card shuffles**"). Longest first so "the one about" wins over
/// "the one", and a bare leading "the" goes last so it only strips what the
/// longer forms left behind ("about the card shuffles" -> "card shuffles").
const LEADING_FILLER: &[&str] = &[
    "the one about",
    "the one with",
    "the one on",
    "the one",
    "about",
    "with",
    "on",
    "the",
];

/// What the turn should do with a topic phrase.
#[derive(Debug, Clone, PartialEq)]
pub enum TopicDecision {
    /// One clear winner: play it and name it.
    Play(Episode),
    /// Two or three equally good matches: ask, in this order.
    Ask(Vec<Episode>),
    /// Nothing scored well enough.
    Miss,
}

/// Strip leading filler words so "about the card shuffles", "the one about card
/// shuffles" and "card shuffles" score identically.
pub fn strip_filler(phrase: &str) -> String {
    let mut rest = phrase.trim().to_lowercase();
    loop {
        let mut stripped = false;
        for filler in LEADING_FILLER {
            if let Some(tail) = strip_leading_word_sequence(&rest, filler) {
                rest = tail;
                stripped = true;
                break;
            }
        }
        if !stripped {
            return rest.trim().to_string();
        }
    }
}

/// `phrase` minus a leading `words` sequence, but only on a word boundary, so
/// "one" does not eat the "one" of "one thousand" — and only when something is
/// left over, so stripping never empties the phrase.
fn strip_leading_word_sequence(phrase: &str, words: &str) -> Option<String> {
    let tail = phrase.strip_prefix(words)?;
    if !tail.is_empty() && !tail.starts_with(' ') {
        return None;
    }
    let tail = tail.trim_start();
    if tail.is_empty() {
        return None;
    }
    Some(tail.to_string())
}

/// Is there anything left to search for once filler and stop words are gone?
///
/// `strip_filler` deliberately never empties a phrase (see
/// [`strip_leading_word_sequence`]), so a phrase that is nothing but filler —
/// "the", "about" — comes back unchanged and then tokenises to nothing. Such a
/// phrase is not a topic at all: the caller falls open to the plain
/// heard-aware play rather than speaking a miss.
pub fn is_searchable(phrase: &str) -> bool {
    !tokens(&strip_filler(phrase)).is_empty()
}

/// The phrase the scorer should see for a topic request on `programme_name`,
/// or `None` when nothing topical is left.
///
/// Two extraction artefacts must not become a question: the model echoing
/// the programme's own name into `episode` ("more or less", "the more or less
/// episode") and the bare word "episode". Scored as-is, each matches every
/// entry whose title carries the brand or the word "episode" and produces a
/// spurious three-way ask (critic finding, 2026-09-13). So the programme's
/// name tokens and "episode(s)" are removed wherever they occur, the leading
/// filler is stripped again (so "the more or less about card shuffles" ends
/// as "card shuffles"), and a phrase with no searchable token left is `None`
/// — the caller then falls open to the plain heard-aware play.
pub fn searchable_topic(phrase: &str, programme_name: &str) -> Option<String> {
    let name_tokens = tokens(programme_name);
    let stripped = strip_filler(phrase);
    let kept: Vec<&str> = stripped
        .split_whitespace()
        .filter(|word| {
            let t = tokens(word);
            // Stop words tokenise to nothing; keep them so the phrase reads
            // naturally — the scorer drops them anyway.
            t.is_empty() || !(name_tokens.contains(&t[0]) || t[0] == "episode")
        })
        .collect();
    let topic = strip_filler(&kept.join(" "));
    if tokens(&topic).is_empty() {
        None
    } else {
        Some(topic)
    }
}

/// Normalised tokens: maximal runs of letters/marks/digits, lowercased, stop
/// words dropped, a trailing plural "s" folded away so "card shuffles" matches
/// "card shuffle".
fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || is_combining_mark(c)))
        .filter(|t| !t.is_empty())
        .filter(|t| !STOP_WORDS.contains(t))
        .map(singularise)
        .collect()
}

fn is_combining_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x0900..=0x0903 | 0x093A..=0x094F)
}

fn singularise(token: &str) -> String {
    if token.len() > 3 && token.ends_with('s') && !token.ends_with("ss") {
        token[..token.len() - 1].to_string()
    } else {
        token.to_string()
    }
}

/// Coverage of the phrase's tokens by the field's tokens, 0..1.
///
/// Asymmetric on purpose, unlike the resolver's title scorer: a description is
/// hundreds of tokens long, so the resolver's reverse-coverage leg would drive
/// every description score to ~0.02 and no topic could ever match. What matters
/// here is "did the listener's words all appear", and the field weights above
/// carry the "where did they appear" half.
fn coverage(phrase_tokens: &[String], field: Option<&str>) -> f32 {
    let Some(field) = field else { return 0.0 };
    let field_tokens = tokens(field);
    if phrase_tokens.is_empty() || field_tokens.is_empty() {
        return 0.0;
    }
    let mut seen: Vec<&String> = Vec::new();
    let mut shared = 0usize;
    for token in phrase_tokens {
        if seen.contains(&token) {
            continue;
        }
        seen.push(token);
        if field_tokens.contains(token) {
            shared += 1;
        }
    }
    shared as f32 / seen.len() as f32
}

/// How well `phrase` matches `episode`: the best of its weighted title,
/// subtitle and description coverage.
pub fn score(phrase: &str, episode: &Episode) -> f32 {
    score_stripped(&tokens(&strip_filler(phrase)), episode)
}

fn score_stripped(phrase_tokens: &[String], episode: &Episode) -> f32 {
    let title = TITLE_WEIGHT * coverage(phrase_tokens, Some(episode.title.as_str()));
    let subtitle = SUBTITLE_WEIGHT * coverage(phrase_tokens, episode.subtitle.as_deref());
    let description = DESCRIPTION_WEIGHT * coverage(phrase_tokens, episode.description.as_deref());
    title.max(subtitle).max(description)
}

/// Rank `episodes` against `phrase` and decide what the turn does.
///
/// Order is score descending, then unheard above heard, then newest above
/// oldest. Top below [`CONFIDENT`] is a miss; runners-up within [`MARGIN`] of
/// the top make it an ask of at most three; otherwise the top plays.
pub fn decide(phrase: &str, episodes: &[Episode]) -> TopicDecision {
    let phrase_tokens = tokens(&strip_filler(phrase));
    let mut ranked: Vec<(f32, &Episode)> = episodes
        .iter()
        .map(|e| (score_stripped(&phrase_tokens, e), e))
        .collect();
    ranked.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.heard.cmp(&b.1.heard))
            .then_with(|| b.1.published_at.cmp(&a.1.published_at))
    });

    let Some(&(top_score, top)) = ranked.first() else {
        return TopicDecision::Miss;
    };
    if top_score < CONFIDENT {
        return TopicDecision::Miss;
    }

    let close: Vec<Episode> = ranked
        .iter()
        .take_while(|(s, _)| *s >= top_score - MARGIN)
        .take(3)
        .map(|(_, e)| (*e).clone())
        .collect();
    if close.len() > 1 {
        TopicDecision::Ask(close)
    } else {
        TopicDecision::Play(top.clone())
    }
}

#[cfg(test)]
#[path = "episode_topic_tests.rs"]
mod episode_topic_tests;
