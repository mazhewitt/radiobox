//! Family-phrase claim tests for the waste-collection skill: the
//! household's actual phrasings, plus the false-positive guards the
//! day-idiom / disposal-locator / put-out extensions need. Moved
//! verbatim from the single-file skill's `mod tests`.

use super::intent::{parse_intent, WasteIntent};
use crate::waste_schedule::Stream;

// ── Family phrases (real, collected from household) ──
//
// Each phrase below was supplied by the household as the way they
// actually ask. Per `feedback_picker_corpus_actual_family_phrasings`,
// these — not synthetic synonyms — drive both the regex and the
// picker corpus.

#[test]
fn family_phrase_1_cardboard_collection() {
    assert_eq!(
        parse_intent("When is the next cardboard collection?"),
        Some(WasteIntent::Next(Stream::Karton))
    );
}

#[test]
fn family_phrase_2_paper_or_cardboard_pickup() {
    // "Is it paper or cardboard pickup this week?" — Karton wins
    // (multi-stream utterance; cardboard appears first in vocab).
    // The reply names "cardboard"; the family asked an either/or
    // question and we pick the soonest of the two — fine in
    // practice because the user can ask the more specific question
    // if they want.
    assert_eq!(
        parse_intent("Is it paper or cardboard pickup this week?"),
        Some(WasteIntent::Next(Stream::Karton))
    );
}

#[test]
fn family_phrase_3_rubbish_on_the_street() {
    // Disposal-locator path: "on the street" is the family idiom.
    assert_eq!(
        parse_intent("What time does the rubbish need to be on the street?"),
        Some(WasteIntent::Next(Stream::Kehricht))
    );
}

#[test]
fn family_phrase_4_put_garbage_out() {
    // "put X out" path. "Garbage" is unambiguous on its own — the
    // utterance shape just needs to reach the long-tail step.
    assert_eq!(
        parse_intent("Can I put the garbage out tonight, or does it have to wait until Tuesday?"),
        Some(WasteIntent::Next(Stream::Kehricht))
    );
}

#[test]
fn family_phrase_5_did_i_miss_green_waste_collection() {
    // "collection" already in the noun list. Green waste is
    // unambiguous.
    assert_eq!(
        parse_intent("Did I miss the green waste collection today?"),
        Some(WasteIntent::Next(Stream::Gruengut))
    );
}

#[test]
fn family_phrase_6_general_trash_day() {
    // "<ambiguous-token> day" idiom — "trash day" is the British
    // family phrasing. "Trash" is ambiguous on its own.
    assert_eq!(
        parse_intent("When is the next general trash day?"),
        Some(WasteIntent::Next(Stream::Kehricht))
    );
}

#[test]
fn family_phrase_7_compost_pickup_tomorrow() {
    assert_eq!(
        parse_intent("Is there a compost pickup tomorrow?"),
        Some(WasteIntent::IsTomorrow(Stream::Gruengut))
    );
}

#[test]
fn family_phrase_8_collect_paper_bundles() {
    // "collect" added to the collection-noun list. Paper is
    // ambiguous but "collect" satisfies the context check.
    assert_eq!(
        parse_intent("What day do they collect the paper bundles?"),
        Some(WasteIntent::Next(Stream::Papier))
    );
}

#[test]
fn family_phrase_9_next_cardboard_day() {
    // Cardboard is unambiguous; this already worked via NEXT_RE.
    assert_eq!(
        parse_intent("When is the next cardboard day?"),
        Some(WasteIntent::Next(Stream::Karton))
    );
}

#[test]
fn family_phrase_extensions_dont_create_false_positives() {
    // The day-idiom / on-the-street / put-out extensions must not
    // claim unrelated utterances.
    // "Throw the paper in the bin" — no stream token in waste sense.
    assert!(parse_intent("throw the paper in the bin").is_none());
    // "Trash this build" — no day idiom, no collection noun.
    assert!(parse_intent("trash this build").is_none());
    // "Find paper documents" — no waste context.
    assert!(parse_intent("find paper documents").is_none());
    // "Put the kettle out before tea" — "put" + "out" but no stream.
    assert!(parse_intent("put the kettle out before tea").is_none());
    // "On the street where you live" — no stream token at all.
    assert!(parse_intent("on the street where you live").is_none());
}
