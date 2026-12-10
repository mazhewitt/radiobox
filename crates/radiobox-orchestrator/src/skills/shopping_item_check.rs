//! Check a heard shopping item before it is sent
//! (.scratch/shopping-list-mishearing/02, openspec change
//! `shopping-item-check-ask-again`, unit A).
//!
//! Building blocks: the settings, the item normaliser, the never-list, the
//! known-items store and [`check`]. `skills::shopping_item_gate` (unit B)
//! wires them into the shopping skill and the follow-up window.
//!
//! The order of [`check`] is the decision record's: known → never → Kev
//! (at or above the hold threshold is ok, below is held) → Kev error or
//! timeout is unavailable. Known and never make no Kev call.

use std::collections::HashSet;
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};

use radiobox_voice::kev::KevRanker;

use crate::config::subsystems::EnvLookup;

/// `RADIOBOX_SHOPPING_ITEM_HOLD_BELOW` when unset or invalid.
pub const DEFAULT_HOLD_BELOW: f64 = 0.5;

/// `RADIOBOX_SHOPPING_KNOWN_ITEMS_PATH` when unset or blank: the state file
/// in the orchestrator's `/var/lib/radiobox/shopping` bind mount.
pub const DEFAULT_KNOWN_ITEMS_PATH: &str = "/var/lib/radiobox/shopping/known-items.txt";

/// The item-check settings, read once at boot into `SubsystemConfig`.
#[derive(Debug, Clone, PartialEq)]
pub struct ShoppingItemCheckSettings {
    /// `RADIOBOX_SHOPPING_ITEM_CHECK`: `on` checks spoken adds. Default off.
    pub enabled: bool,
    /// `RADIOBOX_SHOPPING_ITEM_HOLD_BELOW`: Kev's p(real item) below this is
    /// held. Default 0.5.
    pub hold_below: f64,
    /// `RADIOBOX_SHOPPING_KNOWN_ITEMS_PATH`: the known-items state file.
    pub known_items_path: PathBuf,
}

impl Default for ShoppingItemCheckSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            hold_below: DEFAULT_HOLD_BELOW,
            known_items_path: PathBuf::from(DEFAULT_KNOWN_ITEMS_PATH),
        }
    }
}

impl ShoppingItemCheckSettings {
    /// Parse the settings. Never fails: a bad value is its default with a
    /// warning.
    pub fn from_lookup(get: EnvLookup<'_>) -> Self {
        let raw = get("RADIOBOX_SHOPPING_ITEM_CHECK");
        let enabled = match raw.as_deref().map(|v| v.trim().to_ascii_lowercase()) {
            None => false,
            Some(v) if v.is_empty() || v == "off" => false,
            Some(v) if v == "on" => true,
            Some(_) => {
                tracing::warn!(value = ?raw, "invalid RADIOBOX_SHOPPING_ITEM_CHECK; using off");
                false
            }
        };
        let raw = get("RADIOBOX_SHOPPING_ITEM_HOLD_BELOW");
        let hold_below = match raw.as_deref().map(|v| v.trim().parse::<f64>()) {
            None => DEFAULT_HOLD_BELOW,
            Some(Ok(t)) if (0.0..=1.0).contains(&t) => t,
            Some(_) => {
                tracing::warn!(
                    value = ?raw,
                    "invalid RADIOBOX_SHOPPING_ITEM_HOLD_BELOW; using {DEFAULT_HOLD_BELOW}"
                );
                DEFAULT_HOLD_BELOW
            }
        };
        let known_items_path = get("RADIOBOX_SHOPPING_KNOWN_ITEMS_PATH")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_KNOWN_ITEMS_PATH.to_string());
        Self {
            enabled,
            hold_below,
            known_items_path: PathBuf::from(known_items_path),
        }
    }
}

/// Trimmed, lower-cased, every trailing full stop and "…" off ("um..." is
/// "um"; internal dots stay).
pub fn normalise(item: &str) -> String {
    strip_trailing_dots(&item.to_lowercase()).to_string()
}

/// `text` trimmed, with every trailing full stop and "…" off.
pub fn strip_trailing_dots(text: &str) -> &str {
    text.trim().trim_end_matches(|c: char| c == '.' || c == '…' || c.is_whitespace())
}

/// Words that are never an item on their own.
const NEVER_ALONE: &[&str] = &["that", "it", "me", "this", "them", "the", "some", "lots"];
/// Fragments that mean the recogniser swallowed the command itself.
const NEVER_CONTAINS: &[&str] = &["shopping list", "to the show"];

/// A pronoun or filler alone, a single character, an item holding
/// "shopping list" / "to the show", or only hesitations / bare non-answer
/// words ([`is_non_answer`]). `item` is normalised first.
pub fn is_never(item: &str) -> bool {
    let item = normalise(item);
    NEVER_ALONE.contains(&item.as_str())
        || item.chars().count() <= 1
        || NEVER_CONTAINS.iter().any(|f| item.contains(f))
        || is_non_answer(&item)
}

/// Hesitations: not an item alone, and dropped from the front of a reply
/// (.scratch/shopping-list-mishearing/02, 2026-12-10).
const HESITATIONS: &[&str] = &["um", "umm", "uh", "uhh", "er", "err", "erm", "hmm", "hm", "mm"];
/// Bare words that answer nothing to "What should I add?" ("you" is what the
/// recogniser writes for silence). Not stripped from the front of a reply.
const NON_ANSWERS: &[&str] = &[
    "mmm", "ah", "oh", "eh", "you", "yes", "yeah", "yep", "okay", "ok", "right", "so", "well",
    "bye",
];

/// `token` lower-cased with its punctuation (dots, commas, "…") removed.
fn bare_word(token: &str) -> String {
    token.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

fn is_hesitation(word: &str) -> bool {
    HESITATIONS.contains(&word)
}

/// Only hesitations and bare non-answer words, alone or repeated
/// ("um...", "you.", "uh, um"): not an answer. No word at all is `false`.
pub fn is_non_answer(reply: &str) -> bool {
    let mut words = reply.split_whitespace().map(bare_word).filter(|w| !w.is_empty()).peekable();
    words.peek().is_some()
        && words.all(|w| is_hesitation(&w) || NON_ANSWERS.contains(&w.as_str()))
}

/// `reply` with its leading hesitations dropped ("um, plasters." →
/// "plasters."). Only from the front, and only [`HESITATIONS`].
pub fn strip_leading_hesitation(reply: &str) -> &str {
    let mut rest = reply.trim_start();
    while let Some(token) = rest.split_whitespace().next() {
        if !is_hesitation(&bare_word(token)) {
            break;
        }
        rest = rest[token.len()..].trim_start();
    }
    rest
}

/// The compiled-in seed: one item per line.
const SEED: &str = include_str!("shopping_known_items.txt");

/// Items known to be real: the compiled-in seed plus a state file on the box
/// that grows. A missing or unreadable state file is the seed alone.
#[derive(Debug, Clone)]
pub struct KnownItems {
    path: PathBuf,
    items: HashSet<String>,
}

impl KnownItems {
    /// The seed plus whatever `path` holds (one item per line).
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut items: HashSet<String> = lines(SEED).collect();
        match std::fs::read_to_string(&path) {
            Ok(text) => items.extend(lines(&text)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err,
                    "known shopping items unreadable; using the seed only");
            }
        }
        Self { path, items }
    }

    /// Whether `item` (normalised) is known.
    pub fn contains(&self, item: &str) -> bool {
        self.items.contains(&normalise(item))
    }

    /// Remember `item` (normalised): appended to the state file unless it is
    /// already known. A write failure is logged; the item is still known for
    /// this run.
    pub fn add(&mut self, item: &str) {
        let Some(item) = self.insert(item) else {
            return;
        };
        if let Err(err) = append_line(&self.path, &item) {
            tracing::warn!(path = %self.path.display(), error = %err,
                "could not save a known shopping item");
        }
    }

    /// Know `item` (normalised) for this run without saving it: the
    /// normalised item when it is new, for the caller to save
    /// ([`append_line`]) off the async runtime.
    pub fn insert(&mut self, item: &str) -> Option<String> {
        let item = normalise(item);
        (!item.is_empty() && self.items.insert(item.clone())).then_some(item)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn lines(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines().map(normalise).filter(|l| !l.is_empty())
}

/// Append one item line to the state file (blocking IO).
pub fn append_line(path: &Path, item: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    // One write per line, so concurrent appends never split a line.
    f.write_all(format!("{item}\n").as_bytes())
}

/// What the check concluded about one heard item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ItemCheck {
    /// In the known-items store: send.
    Known,
    /// On the never-list: hold.
    Never,
    /// Kev's p(real item) at or above the threshold: send.
    KevOk(f64),
    /// Kev's p(real item) below the threshold: hold.
    KevHeld(f64),
    /// Kev errored or timed out: send as today.
    KevUnavailable,
}

impl ItemCheck {
    /// Kev's p(real item), when Kev answered (the `item_p` log value).
    pub fn p(&self) -> Option<f64> {
        match self {
            ItemCheck::KevOk(p) | ItemCheck::KevHeld(p) => Some(*p),
            _ => None,
        }
    }

    /// The `item_check` log value.
    pub fn as_str(&self) -> &'static str {
        match self {
            ItemCheck::Known => "known",
            ItemCheck::Never => "never",
            ItemCheck::KevOk(_) => "kev_ok",
            ItemCheck::KevHeld(_) => "kev_held",
            ItemCheck::KevUnavailable => "kev_unavailable",
        }
    }
}

/// Who answers "is this a real item?": Kev in production, a stub in tests.
pub trait ItemJudge {
    /// p(real item) for the normalised `item`, or an error.
    fn real_item_p(&self, item: &str) -> impl Future<Output = anyhow::Result<f64>> + Send;
}

impl ItemJudge for KevRanker {
    fn real_item_p(&self, item: &str) -> impl Future<Output = anyhow::Result<f64>> + Send {
        KevRanker::real_item_p(self, item)
    }
}

/// Check `item` in order: known → never → Kev. Known and never ask no one.
pub async fn check<J: ItemJudge>(
    item: &str,
    known: &KnownItems,
    judge: &J,
    hold_below: f64,
) -> ItemCheck {
    let item = normalise(item);
    if known.contains(&item) {
        return ItemCheck::Known;
    }
    if is_never(&item) {
        return ItemCheck::Never;
    }
    match judge.real_item_p(&item).await {
        Ok(p) if p >= hold_below => ItemCheck::KevOk(p),
        Ok(p) => ItemCheck::KevHeld(p),
        Err(err) => {
            tracing::warn!(error = %err, "Kev item check unavailable");
            ItemCheck::KevUnavailable
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Answers a fixed p (or an error) and records each item asked.
    struct StubJudge {
        answer: Result<f64, &'static str>,
        asked: Mutex<Vec<String>>,
    }

    impl StubJudge {
        fn new(answer: Result<f64, &'static str>) -> Self {
            Self {
                answer,
                asked: Mutex::new(Vec::new()),
            }
        }
    }

    impl ItemJudge for StubJudge {
        fn real_item_p(&self, item: &str) -> impl Future<Output = anyhow::Result<f64>> + Send {
            self.asked.lock().unwrap().push(item.to_string());
            let answer = self.answer.map_err(anyhow::Error::msg);
            async move { answer }
        }
    }

    /// Fails the test if asked at all.
    struct MustNotAsk;

    impl ItemJudge for MustNotAsk {
        fn real_item_p(&self, item: &str) -> impl Future<Output = anyhow::Result<f64>> + Send {
            panic!("Kev must not be asked about {item:?}");
            #[allow(unreachable_code)]
            async move { Ok(1.0) }
        }
    }

    fn settings(pairs: &[(&str, &str)]) -> ShoppingItemCheckSettings {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        ShoppingItemCheckSettings::from_lookup(&move |name| map.get(name).cloned())
    }

    fn known_in(dir: &tempfile::TempDir) -> KnownItems {
        KnownItems::load(dir.path().join("known-items.txt"))
    }

    // ── settings ────────────────────────────────────────────────────────

    #[test]
    fn the_check_is_off_with_hold_below_half_by_default() {
        assert_eq!(settings(&[]), ShoppingItemCheckSettings::default());
        assert_eq!(
            settings(&[]),
            ShoppingItemCheckSettings {
                enabled: false,
                hold_below: 0.5,
                known_items_path: PathBuf::from("/var/lib/radiobox/shopping/known-items.txt"),
            }
        );
    }

    #[test]
    fn the_known_items_path_is_read_and_blank_is_the_default() {
        let path = |v| settings(&[("RADIOBOX_SHOPPING_KNOWN_ITEMS_PATH", v)]).known_items_path;
        assert_eq!(path(" /tmp/known.txt "), PathBuf::from("/tmp/known.txt"));
        assert_eq!(path(""), PathBuf::from(DEFAULT_KNOWN_ITEMS_PATH));
    }

    #[test]
    fn on_and_off_parse_and_anything_else_is_off() {
        assert!(settings(&[("RADIOBOX_SHOPPING_ITEM_CHECK", " ON ")]).enabled);
        assert!(!settings(&[("RADIOBOX_SHOPPING_ITEM_CHECK", "off")]).enabled);
        for bad in ["true", "1", "yes", "enabled"] {
            assert!(!settings(&[("RADIOBOX_SHOPPING_ITEM_CHECK", bad)]).enabled, "{bad}");
        }
    }

    #[test]
    fn hold_below_parses_within_zero_to_one_else_the_default() {
        let hb = |v| settings(&[("RADIOBOX_SHOPPING_ITEM_HOLD_BELOW", v)]).hold_below;
        assert_eq!(hb("0.35"), 0.35);
        assert_eq!(hb("0"), 0.0);
        assert_eq!(hb("1"), 1.0);
        for bad in ["-0.1", "1.01", "half", "", "NaN"] {
            assert_eq!(hb(bad), 0.5, "{bad}");
        }
    }

    // ── normalise and the never-list ────────────────────────────────────

    #[test]
    fn normalise_trims_lowercases_and_strips_trailing_full_stops() {
        assert_eq!(normalise("  Oat Milk. "), "oat milk");
        assert_eq!(normalise("etc.."), "etc");
        assert_eq!(normalise("M&M's"), "m&m's");
    }

    #[test]
    fn pronouns_and_fillers_alone_are_never_items() {
        for w in ["that", "It", "me.", "this", "them", "the", "some", "lots"] {
            assert!(is_never(w), "{w}");
        }
        // Only alone: inside a real item they are fine.
        for ok in ["some eggs", "the good butter", "lots of lemons", "tomato paste"] {
            assert!(!is_never(ok), "{ok}");
        }
    }

    #[test]
    fn normalise_strips_every_trailing_full_stop_and_ellipsis() {
        assert_eq!(normalise("um..."), "um");
        assert_eq!(normalise("Cheddar…"), "cheddar");
        assert_eq!(normalise("cheddar. …"), "cheddar");
        assert_eq!(normalise("a.b."), "a.b");
    }

    #[test]
    fn a_hesitation_or_bare_non_answer_is_never_an_item() {
        for w in [
            "um", "Umm.", "uh", "uhh", "er", "err", "erm", "hmm", "hm", "mm", "mmm", "ah", "oh",
            "eh", "you", "yes", "yeah", "yep", "okay", "OK", "right", "so", "well", "bye",
            "um um", "uh, um", "um...",
        ] {
            assert!(is_never(w), "{w}");
        }
        for ok in ["plasters", "umami paste", "yeast", "okra", "sour cream"] {
            assert!(!is_never(ok), "{ok}");
        }
    }

    #[test]
    fn a_reply_of_only_hesitation_or_non_answer_words_is_no_answer() {
        for r in ["um...", "you.", "um um.", "uh, um", "Yeah.", "okay", "bye!", "hmm…"] {
            assert!(is_non_answer(r), "{r}");
        }
        for r in ["", "...", "um, plasters.", "plasters", "you know what", "eggs"] {
            assert!(!is_non_answer(r), "{r}");
        }
    }

    #[test]
    fn only_leading_hesitations_are_stripped() {
        assert_eq!(strip_leading_hesitation("um, plasters."), "plasters.");
        assert_eq!(strip_leading_hesitation("uh the cheddar"), "the cheddar");
        assert_eq!(strip_leading_hesitation("Um uh... oat milk"), "oat milk");
        assert_eq!(strip_leading_hesitation("plasters um"), "plasters um");
        // Non-answer words are not hesitations: kept.
        assert_eq!(strip_leading_hesitation("yes eggs"), "yes eggs");
        assert_eq!(strip_leading_hesitation("umami"), "umami");
    }

    #[test]
    fn a_single_character_is_never_an_item() {
        assert!(is_never("x"));
        assert!(is_never(" A. "));
        assert!(!is_never("ox"));
    }

    #[test]
    fn the_command_swallowed_into_the_item_is_never_an_item() {
        assert!(is_never("eggs to the shopping list"));
        assert!(is_never("boxes to the show."));
        assert!(!is_never("show cards"));
    }

    // ── the known-items store ───────────────────────────────────────────

    #[test]
    fn the_seed_holds_the_79_good_probe_items() {
        let dir = tempfile::tempdir().unwrap();
        let known = known_in(&dir);
        assert_eq!(SEED.lines().filter(|l| !l.trim().is_empty()).count(), 79);
        for item in ["feta cheese", "Oat Milk.", "m&m's", "cinnamon", "2x coconut milk"] {
            assert!(known.contains(item), "{item}");
        }
        assert!(!known.contains("weeknd"));
    }

    #[test]
    fn an_added_item_is_known_and_survives_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let mut known = known_in(&dir);
        known.add(" Halloumi. ");
        assert!(known.contains("halloumi"));
        assert!(known_in(&dir).contains("HALLOUMI"));
    }

    #[test]
    fn add_does_not_duplicate_lines() {
        let dir = tempfile::tempdir().unwrap();
        let mut known = known_in(&dir);
        known.add("halloumi");
        known.add("Halloumi");
        known_in(&dir).add("halloumi");
        known.add("butter"); // already in the seed
        let text = std::fs::read_to_string(dir.path().join("known-items.txt")).unwrap();
        assert_eq!(text, "halloumi\n");
    }

    #[test]
    fn an_unreadable_state_file_is_the_seed_only() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the file should be: reading it fails.
        let path = dir.path().join("known-items.txt");
        std::fs::create_dir(&path).unwrap();
        let mut known = KnownItems::load(&path);
        assert!(known.contains("butter"));
        known.add("halloumi"); // the write fails too; never an error
        assert!(known.contains("halloumi"));
        // And a missing parent directory is the seed too.
        let missing = KnownItems::load(dir.path().join("no/such/dir/known.txt"));
        assert!(missing.contains("butter"));
    }

    // ── check ───────────────────────────────────────────────────────────

    #[tokio::test]
    async fn a_known_item_is_known_without_asking_kev() {
        let dir = tempfile::tempdir().unwrap();
        let got = check("Oat Milk.", &known_in(&dir), &MustNotAsk, 0.5).await;
        assert_eq!(got, ItemCheck::Known);
        assert_eq!(got.as_str(), "known");
    }

    #[tokio::test]
    async fn a_never_item_is_never_without_asking_kev() {
        let dir = tempfile::tempdir().unwrap();
        for item in ["that", "x", "boxes to the show."] {
            let got = check(item, &known_in(&dir), &MustNotAsk, 0.5).await;
            assert_eq!(got, ItemCheck::Never, "{item}");
        }
        assert_eq!(ItemCheck::Never.as_str(), "never");
    }

    /// Known is checked before never: a known item that would trip the
    /// never-list is still known.
    #[tokio::test]
    async fn known_wins_over_never() {
        let dir = tempfile::tempdir().unwrap();
        let mut known = known_in(&dir);
        known.add("me");
        assert_eq!(check("me", &known, &MustNotAsk, 0.5).await, ItemCheck::Known);
    }

    #[tokio::test]
    async fn kev_at_or_above_hold_below_is_ok_and_below_is_held() {
        let dir = tempfile::tempdir().unwrap();
        let known = known_in(&dir);
        let at = StubJudge::new(Ok(0.5));
        assert_eq!(check(" Halloumi. ", &known, &at, 0.5).await, ItemCheck::KevOk(0.5));
        assert_eq!(*at.asked.lock().unwrap(), vec!["halloumi".to_string()]);
        let below = StubJudge::new(Ok(0.49));
        let got = check("weeknd", &known, &below, 0.5).await;
        assert_eq!(got, ItemCheck::KevHeld(0.49));
        assert_eq!(got.as_str(), "kev_held");
        assert_eq!(ItemCheck::KevOk(0.9).as_str(), "kev_ok");
        // The threshold is the caller's, not a constant.
        assert_eq!(check("weeknd", &known, &below, 0.4).await, ItemCheck::KevOk(0.49));
    }

    #[tokio::test]
    async fn a_kev_error_is_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let judge = StubJudge::new(Err("timed out"));
        let got = check("halloumi", &known_in(&dir), &judge, 0.5).await;
        assert_eq!(got, ItemCheck::KevUnavailable);
        assert_eq!(got.as_str(), "kev_unavailable");
    }
}
