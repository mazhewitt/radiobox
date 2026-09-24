//! Double Metaphone keys for the sound-alike artist step of
//! `resolve_outcome` (`.scratch/search-improvements/16-spotify-soundalike-artist-names.md`).

/// Shortest Double Metaphone code allowed to match. Single-letter codes
/// ("a"/"U2" → `A`, "the" → `0`/`T`) match far too much. 2, not the
/// resolver's 4 (`MIN_PHONETIC_CODE_LEN`), so "wren"/"ren" (`RN`) survive.
const MIN_PHONETIC_CODE_LEN: usize = 2;

/// Double Metaphone primary + alternate codes of an already-normalised
/// (space-free) name. Code length is uncapped (rphonetic defaults to 4,
/// which would make "lovecattribute" collide with "lovecat" on `LFKT`), so
/// the codes equal the `double-metaphone` npm package's ("lovecat"/"luvcat"
/// → `LFKT`, "wren"/"ren" → `RN`). Codes shorter than
/// [`MIN_PHONETIC_CODE_LEN`] are dropped.
pub(super) fn phonetic_keys(normalised: &str) -> Vec<String> {
    let encoded = rphonetic::DoubleMetaphone::new(None).double_metaphone(normalised);
    let mut keys = vec![encoded.primary(), encoded.alternate()];
    keys.retain(|k| k.len() >= MIN_PHONETIC_CODE_LEN);
    keys.dedup();
    keys
}
