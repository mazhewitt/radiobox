//! `WasteCollectionSkill` — household waste-collection lookup for the
//! Küsnacht municipal calendar.
//!
//! Closed-vocab regex-claim skill: the utterance shape is bounded
//! ("when's the next <stream>?", "is <stream> tomorrow?", "what's the
//! next collection?"). No LLM in the runtime path — two spikes
//! established gemma4:e4b cannot be trusted for calendar arithmetic on
//! this data, so the regex hands off directly to the deterministic
//! resolver in [`crate::waste_schedule`].
//!
//! Picker-advertised + aggregator-registered. The aggregator tool
//! (`waste_collection_query`) is the safety net for ASR-degraded turns
//! where the regex couldn't latch onto a stream noun.

use std::sync::LazyLock;

use async_trait::async_trait;
use chrono::{Datelike, Duration, Local, NaiveDate, Weekday};
use radiobox_common::skill_prompts::{waste_collection_tools, WASTE_COLLECTION_PROMPT_FRAGMENT};
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use regex::Regex;
use serde_json::{json, Value};

use super::shared::normalise_utterance;
use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::waste_schedule::{LoadError, Stream, StreamLoaderRegistry};

/// What flavour of waste-collection question the user asked. Drives the
/// reply template: a `Next` query renders "X is next on …", an `IsToday`
/// query renders a direct yes/no with the next date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WasteIntent {
    Next(Stream),
    NextAny,
    IsToday(Stream),
    IsTomorrow(Stream),
    /// "Is it <stream> day on <weekday>?" — matches the next upcoming
    /// instance of that weekday and reports whether it is a collection
    /// date for the given stream.
    IsOnWeekday(Stream, Weekday),
    /// "How many <stream> days this month?" — filters the loader's
    /// upcoming-date list to the current calendar month.
    CountInMonth(Stream),
}

impl WasteIntent {
    fn stream(self) -> Option<Stream> {
        match self {
            WasteIntent::Next(s)
            | WasteIntent::IsToday(s)
            | WasteIntent::IsTomorrow(s)
            | WasteIntent::IsOnWeekday(s, _)
            | WasteIntent::CountInMonth(s) => Some(s),
            WasteIntent::NextAny => None,
        }
    }

    fn diagnostic_id(self) -> &'static str {
        match self {
            WasteIntent::Next(_) => "next",
            WasteIntent::NextAny => "next_any",
            WasteIntent::IsToday(_) => "is_today",
            WasteIntent::IsTomorrow(_) => "is_tomorrow",
            WasteIntent::IsOnWeekday(_, _) => "is_on_weekday",
            WasteIntent::CountInMonth(_) => "count_in_month",
        }
    }
}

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
struct StreamToken {
    token: &'static str,
    stream: Stream,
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

fn match_token(fragment: &str) -> Option<&'static StreamToken> {
    let needle = fragment.to_lowercase();
    STREAM_TOKENS.iter().find(|st| needle.contains(st.token))
}

/// Match a stream from a normalised utterance fragment. Returns the
/// first table entry whose token appears in the fragment.
pub(crate) fn parse_stream(fragment: &str) -> Option<Stream> {
    match_token(fragment).map(|st| st.stream)
}

fn utterance_has_collection_noun(n: &str) -> bool {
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
fn token_is_in_day_phrasing(token: &str, utterance: &str) -> bool {
    let pat = format!("{token} day");
    utterance.contains(&pat)
}

/// "Put the X out (tonight/tomorrow/...)" — the British family idiom
/// for "is it bin day soon". Anchored to "put" + (the/my/our) + token
/// + "out" so we don't over-match.
fn utterance_has_put_out(token: &str, utterance: &str) -> bool {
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
fn utterance_has_disposal_locator(utterance: &str) -> bool {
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
fn resolve_stream_with_context(fragment: &str, utterance: &str) -> Option<Stream> {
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

/// Map a tool-call `stream` argument (canonical id from the schema, or
/// the wildcard `any`) to a `WasteIntent`. Used by the aggregator-tool
/// dispatch path.
fn intent_from_tool_stream(stream: &str) -> Option<WasteIntent> {
    match stream {
        "karton" => Some(WasteIntent::Next(Stream::Karton)),
        "papier" => Some(WasteIntent::Next(Stream::Papier)),
        "kehricht" => Some(WasteIntent::Next(Stream::Kehricht)),
        "gruengut" => Some(WasteIntent::Next(Stream::Gruengut)),
        "christbaum" => Some(WasteIntent::Next(Stream::Christbaum)),
        "laub" => Some(WasteIntent::Next(Stream::Laub)),
        "sonderabfall_kuesnacht" => Some(WasteIntent::Next(Stream::SonderabfallKuesnacht)),
        "mr_green" => Some(WasteIntent::Next(Stream::MrGreen)),
        "any" => Some(WasteIntent::NextAny),
        _ => None,
    }
}

// Closed-vocab regexes. We do NOT match bare "when is the next thing"
// (no stream token) — the spec is explicit: a stream token (or the
// "next collection" phrasing) is required. This keeps the skill from
// shadowing weather / timer / BBC claims.
static IS_TOMORROW_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bis(?:\s+the)?\s+(?P<frag>.+?)\s+(?:collection\s+)?tomorrow\??$").unwrap()
});
static IS_TODAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bis(?:\s+the)?\s+(?P<frag>.+?)\s+(?:collection\s+)?today\??$").unwrap()
});
static NEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(?:when(?:'s|\s+is)?(?:\s+the)?\s+(?:next\s+)?(?P<frag>.+?)|next\s+(?P<frag2>.+?))(?:\s+(?:pickup|collection|sammlung|abfuhr))?\??$",
    )
    .unwrap()
});
// Cross-stream "next collection/pickup" with no stream noun. Per spec
// scenario "Cross-stream 'next pickup' claims as next_any": "what's
// the next pickup?" must resolve to NextAny, NOT to MrGreen. So the
// pattern accepts both "collection" and "pickup" as the trailing noun.
static NEXT_ANY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:what(?:'s|\s+is)?(?:\s+the)?\s+next\s+(?:collection|pickup)|when(?:'s|\s+is)?(?:\s+the)?\s+next\s+(?:waste\s+)?(?:collection|pickup))\??$",
    )
    .unwrap()
});
static GERMAN_NEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:wann\s+(?:ist|kommt)\s+(?:die|der)\s+n[äa]chste\s+(?P<frag>.+?))(?:\s*sammlung|\s*abfuhr)?\??$").unwrap()
});
// "Is it Mr Green day on Monday?" / "Is it cardboard collection on
// Thursday?" — bind a stream fragment to a target weekday.
static IS_ON_WEEKDAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bis\s+(?:it\s+)?(?P<frag>.+?)\s+(?:day\s+|collection\s+|pickup\s+)?on\s+(?P<weekday>monday|tuesday|wednesday|thursday|friday|saturday|sunday)\??$",
    )
    .unwrap()
});
// "Is Tuesday a Mr Green day?" — inverted shape.
static WEEKDAY_IS_DAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bis\s+(?P<weekday>monday|tuesday|wednesday|thursday|friday|saturday|sunday)\s+a\s+(?P<frag>.+?)\s+(?:day|collection|pickup)\??$",
    )
    .unwrap()
});
// "How many Mr Green days this month?" / "how many cardboard
// pickups this month?". The trailing noun ("days", "pickups",
// "collections") plus "this month" anchors it to the count-month
// intent.
static COUNT_MONTH_EN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bhow\s+many\s+(?P<frag>.+?)\s+(?:days|pickups|collections)\s+(?:this|in\s+(?:this|the))\s+month\??$",
    )
    .unwrap()
});
// "Wie viele Mr Green Tage diesen Monat?" — DE shape.
static COUNT_MONTH_DE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bwie\s+viele\s+(?P<frag>.+?)(?:[\s-](?:tage|abholungen|sammlungen))?\s+(?:diesen|in\s+diesem)\s+monat\??$",
    )
    .unwrap()
});

fn parse_weekday(s: &str) -> Option<Weekday> {
    match s.to_lowercase().as_str() {
        "monday" => Some(Weekday::Mon),
        "tuesday" => Some(Weekday::Tue),
        "wednesday" => Some(Weekday::Wed),
        "thursday" => Some(Weekday::Thu),
        "friday" => Some(Weekday::Fri),
        "saturday" => Some(Weekday::Sat),
        "sunday" => Some(Weekday::Sun),
        _ => None,
    }
}

/// Parse `utt` into a `WasteIntent`. Returns `None` when the utterance
/// doesn't look like a waste-collection query. Ambiguous single-word
/// stream tokens (paper, leaves, trash, rubbish, bins, hazardous) only
/// claim when the utterance also contains an explicit waste-collection
/// noun (collection / pickup / pick up / abfuhr / sammlung / abholung).
fn parse_intent(utt: &str) -> Option<WasteIntent> {
    let n = normalise_utterance(utt);

    // 1. Stream-less "what's the next collection/pickup".
    if NEXT_ANY_RE.is_match(&n) {
        return Some(WasteIntent::NextAny);
    }

    // 2. Count-month — "how many <stream> days/pickups/collections
    //    this month?" / "wie viele <stream> diesen Monat?". Mr. Green
    //    brand-name tokens flow through the same vocab.
    if let Some(caps) = COUNT_MONTH_EN_RE.captures(&n) {
        if let Some(s) = resolve_stream_with_context(&caps["frag"], &n) {
            return Some(WasteIntent::CountInMonth(s));
        }
    }
    if let Some(caps) = COUNT_MONTH_DE_RE.captures(&n) {
        if let Some(s) = parse_stream(&caps["frag"]) {
            return Some(WasteIntent::CountInMonth(s));
        }
    }

    // 3. Weekday yes/no — "is it <stream> day on <weekday>?" / "is
    //    <weekday> a <stream> day?". Reported via IsOnWeekday so the
    //    reply names the specific weekday's date.
    if let Some(caps) = IS_ON_WEEKDAY_RE.captures(&n) {
        if let (Some(s), Some(wd)) = (
            resolve_stream_with_context(&caps["frag"], &n),
            parse_weekday(&caps["weekday"]),
        ) {
            return Some(WasteIntent::IsOnWeekday(s, wd));
        }
    }
    if let Some(caps) = WEEKDAY_IS_DAY_RE.captures(&n) {
        if let (Some(s), Some(wd)) = (
            resolve_stream_with_context(&caps["frag"], &n),
            parse_weekday(&caps["weekday"]),
        ) {
            return Some(WasteIntent::IsOnWeekday(s, wd));
        }
    }

    // 4. Today/tomorrow yes/no.
    if let Some(caps) = IS_TODAY_RE.captures(&n) {
        if let Some(s) = resolve_stream_with_context(&caps["frag"], &n) {
            return Some(WasteIntent::IsToday(s));
        }
    }
    if let Some(caps) = IS_TOMORROW_RE.captures(&n) {
        if let Some(s) = resolve_stream_with_context(&caps["frag"], &n) {
            return Some(WasteIntent::IsTomorrow(s));
        }
    }

    // 5. German "wann ist die nächste …" — compound nouns
    //    (Kartonsammlung, Grüngutabfuhr, Laubabfuhr) already carry the
    //    collection noun, so ambiguity isn't an issue here.
    if let Some(caps) = GERMAN_NEXT_RE.captures(&n) {
        if let Some(s) = parse_stream(&caps["frag"]) {
            return Some(WasteIntent::Next(s));
        }
    }

    // 6. "when's the next <stream>" / "next <stream>". Apply the
    //    ambiguity rule: single ambiguous tokens (paper, leaves, ...)
    //    require an explicit collection noun somewhere in the utterance.
    if let Some(caps) = NEXT_RE.captures(&n) {
        let frag = caps
            .name("frag")
            .or_else(|| caps.name("frag2"))
            .map(|m| m.as_str())
            .unwrap_or("");
        if let Some(s) = resolve_stream_with_context(frag, &n) {
            return Some(WasteIntent::Next(s));
        }
    }

    // 5. Long-tail: utterance contains a recognisable stream token AND
    //    one of the waste-context indicators:
    //    - explicit collection noun ("collection", "collect", "pickup",
    //      "pick up", "abfuhr", "sammlung", "abholung")
    //    - "<token> day" idiom ("trash day", "garbage day", "rubbish day")
    //    - disposal locator ("on the street", "am Strassenrand")
    //    - "put the X out" idiom
    //
    //    Generic temporal keywords like "when" / "next" are NOT enough
    //    — they would admit "when do the leaves fall" or "next paper
    //    round".
    if let Some(tok) = match_token(&n) {
        if utterance_has_collection_noun(&n)
            || token_is_in_day_phrasing(tok.token, &n)
            || utterance_has_disposal_locator(&n)
            || utterance_has_put_out(tok.token, &n)
        {
            return Some(WasteIntent::Next(tok.stream));
        }
    }
    None
}

pub struct WasteCollectionSkill;

impl WasteCollectionSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WasteCollectionSkill {
    fn default() -> Self {
        Self::new()
    }
}

/// Aggregator tail — after `maths` (which is 8). Picker-advertised so
/// ASR-degraded turns fall through to the aggregator union as a safety
/// net (per `feedback_picker_as_overlay_not_replacement`).
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: true,
    aggregator_order: Some(9),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for WasteCollectionSkill {
    fn id(&self) -> &'static str {
        "waste-collection"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        "household waste-collection schedule — cardboard, paper, refuse, green waste, Christmas \
         tree, leaves, Mr. Green private pickup"
    }

    /// Legacy seam — kept `None` so the aggregator retains the
    /// `waste_collection_query` tool for ASR-degraded turns.
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }

    /// Cheap regex probe. Per the routing spec: no LLM, no I/O, fully
    /// deterministic. Returns `Some` only when the utterance contains
    /// both a waste-shape verb and a recognised stream token (or is the
    /// stream-less "next collection" shape).
    async fn claim(&self, _ctx: &OrchestratorContext, utt: &Utterance) -> Option<Claim> {
        let _intent = parse_intent(&utt.text)?;
        Some(Claim::empty().with_diagnostic("waste-collection"))
    }

    /// Three dispatch paths:
    /// 1. Regex-claimed: a `Claim::empty()` is handed back; re-parse
    ///    the utterance, look up the date, render the appropriate
    ///    template (via=Regex).
    /// 2. Picker-routed (no claim was stashed): try the same regex
    ///    parse; if it misses, return an "unknown stream" reply rather
    ///    than calling an LLM. The picker is the routing mechanism, so
    ///    activations attribute via=Llm.
    /// 3. Aggregator-routed (claim carries a `ResolvedPlayable::
    ///    WasteCollectionQuery`): trust the tool's `stream` arg.
    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        mut claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        if let Some(resolved) = claim.stored_resolved.take() {
            return dispatch_waste_resolved(ctx, &resolved, IntentVia::Llm).await;
        }
        let via = via_from_claim(&claim);
        match parse_intent(&utt.text) {
            Some(intent) => dispatch_intent(ctx, intent, via).await,
            None => render_unknown_stream(ctx, via).await,
        }
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(WASTE_COLLECTION_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        waste_collection_tools()
    }
}

/// Aggregator demux entry point (called from `llm_fallthrough::
/// dispatch_resolved` when the LLM emits `waste_collection_query`).
pub(super) async fn dispatch_waste_resolved(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let stream_str = match &resolved.playable {
        ResolvedPlayable::WasteCollectionQuery { stream } => stream.as_str(),
        other => {
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("dispatch_waste_resolved received non-waste playable: {other:?}"),
            ));
        }
    };
    match intent_from_tool_stream(stream_str) {
        Some(intent) => dispatch_intent(ctx, intent, via).await,
        None => render_unknown_stream(ctx, via).await,
    }
}

/// The router calls `dispatch` either after the claim layer returned
/// `Some(Claim::empty())` (regex path) OR after the picker selected
/// this skill without a prior claim. The regex `claim()` always stamps
/// `diagnostic = "waste-collection"`; absence of that stamp means the
/// picker routed us here, so attribute via=Llm in activations.
fn via_from_claim(claim: &Claim) -> IntentVia {
    if claim.diagnostic.as_deref() == Some("waste-collection") {
        IntentVia::Regex
    } else {
        IntentVia::Llm
    }
}

fn no_schedule_prose(year: i32) -> String {
    format!("I don't have a waste calendar for {year}. The schedule needs updating.")
}

async fn dispatch_intent(
    ctx: &OrchestratorContext,
    intent: WasteIntent,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let today = today_local();
    let registry = ctx.state.waste_loader_registry.as_ref();
    let prose = render_for_intent(intent, today, registry);
    let activation = activation_args(intent);
    let _ = dispatch_confirmation(&ctx.state, &prose).await;
    Ok(SkillOutcome {
        via,
        tool: Some("waste_collection_query".to_string()),
        result: json!({
            "command": "waste_collection_query",
            "stream": intent.stream().map(Stream::id).unwrap_or("any"),
            "spoken": prose,
            "today": today.to_string(),
        }),
        confirmation: None,
        activation_args: activation,
        attributed_skill: Some("waste-collection"),
        follow_up: None,
    })
}

fn activation_args(intent: WasteIntent) -> Value {
    json!({
        "stream": intent.stream().map(Stream::id).unwrap_or("any"),
        "intent": intent.diagnostic_id(),
    })
}

async fn render_unknown_stream(
    ctx: &OrchestratorContext,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let prose = "I didn't catch which collection you meant. \
                 You can ask about cardboard, paper, refuse, green waste, Christmas tree, or leaves."
        .to_string();
    let _ = dispatch_confirmation(&ctx.state, &prose).await;
    Ok(SkillOutcome {
        via,
        tool: Some("waste_collection_query".to_string()),
        result: json!({
            "command": "waste_collection_query",
            "state": "unknown_stream",
            "spoken": prose,
        }),
        confirmation: None,
        activation_args: json!({"intent": "unknown_stream"}),
        attributed_skill: Some("waste-collection"),
        follow_up: None,
    })
}

fn today_local() -> NaiveDate {
    let now = Local::now();
    NaiveDate::from_ymd_opt(now.year(), now.month(), now.day()).expect("valid local date")
}

// ── Rendering ───────────────────────────────────────────────────────────

/// User-facing message when the Mr. Green API call fails. Per the
/// freshness-failure spec: never fall back to LLM guessing; this exact
/// phrasing is what the user hears.
const MR_GREEN_NETWORK_PROSE: &str = "I can't reach Mr. Green right now.";

/// Render an intent against the per-stream loader registry. Each
/// branch handles its own `LoadError` mapping so the failure message
/// reflects the stream that actually failed.
fn render_for_intent(
    intent: WasteIntent,
    today: NaiveDate,
    registry: &StreamLoaderRegistry,
) -> String {
    match intent {
        WasteIntent::Next(stream) => match registry.dates(stream, today) {
            Ok(dates) => render_next_date(stream, today, dates[0]),
            Err(err) => render_load_error(stream, err, today),
        },
        WasteIntent::NextAny => render_next_any(registry, today),
        WasteIntent::IsToday(stream) => match registry.dates(stream, today) {
            Ok(dates) if dates[0] == today => format!(
                "Yes, {label} collection is today, {weekday}.",
                label = stream.english(),
                weekday = weekday_name(today),
            ),
            Ok(dates) => format!(
                "No, {label} is next on {date_phrase}.",
                label = stream.english(),
                date_phrase = full_date_phrase(today, dates[0]),
            ),
            Err(err) => render_load_error(stream, err, today),
        },
        WasteIntent::IsTomorrow(stream) => {
            let tomorrow = today + Duration::days(1);
            match registry.dates(stream, today) {
                Ok(dates) if dates[0] == tomorrow => format!(
                    "Yes, {label} collection is tomorrow, {weekday} the {ordinal}.",
                    label = stream.english(),
                    weekday = weekday_name(tomorrow),
                    ordinal = ordinal(tomorrow.day()),
                ),
                Ok(dates) => format!(
                    "No, {label} is next on {date_phrase}.",
                    label = stream.english(),
                    date_phrase = full_date_phrase(today, dates[0]),
                ),
                Err(err) => render_load_error(stream, err, today),
            }
        }
        WasteIntent::IsOnWeekday(stream, weekday) => match registry.dates(stream, today) {
            Ok(dates) => render_is_on_weekday(stream, today, weekday, &dates),
            Err(err) => render_load_error(stream, err, today),
        },
        WasteIntent::CountInMonth(stream) => match registry.dates(stream, today) {
            Ok(dates) => render_count_month(stream, today, &dates),
            Err(err) => render_load_error(stream, err, today),
        },
    }
}

/// Cross-stream "next collection" — iterate every stream through the
/// registry, find the soonest first-date. Mr. Green's failure is
/// isolated per the freshness-failure spec: a network failure tags an
/// acknowledgement onto the municipal answer rather than failing the
/// whole reply.
fn render_next_any(registry: &StreamLoaderRegistry, today: NaiveDate) -> String {
    let mut best_municipal: Option<(Stream, NaiveDate)> = None;
    let mut best_mr_green: Option<NaiveDate> = None;
    let mut mr_green_failed = false;
    let mut last_yaml_exhausted: Option<NaiveDate> = None;
    let mut municipal_yaml_missing = false;

    for &stream in Stream::all() {
        match registry.dates(stream, today) {
            Ok(dates) => {
                let first = dates[0];
                if stream == Stream::MrGreen {
                    best_mr_green = Some(first);
                } else {
                    best_municipal = match best_municipal {
                        None => Some((stream, first)),
                        Some((_, d)) if first < d => Some((stream, first)),
                        cur => cur,
                    };
                }
            }
            Err(LoadError::YamlExhausted { last_date, .. }) => {
                if let Some(d) = last_date {
                    last_yaml_exhausted = Some(last_yaml_exhausted.map_or(d, |cur| cur.max(d)));
                }
            }
            Err(LoadError::YamlMissing) if stream == Stream::MrGreen => {
                // Mr. Green is unwired (e.g. boot-time failure to
                // build the reqwest client, or test harnesses with
                // no client attached). Silent — this is "no source
                // configured", not a transient outage worth surfacing
                // on a cross-stream answer.
            }
            Err(LoadError::YamlMissing) => {
                // No municipal YAML for the current year. Tracked
                // separately from YamlExhausted so the no-answer
                // branch below can render the "no waste calendar"
                // prose rather than fabricating a past date.
                municipal_yaml_missing = true;
            }
            Err(_) if stream == Stream::MrGreen => {
                mr_green_failed = true;
            }
            Err(_) => {
                // Other transient errors on municipal streams are
                // silently dropped — `next_any` just picks the next
                // eligible stream, matching the prior behaviour.
            }
        }
    }

    // Pick the soonest across both pools.
    let best: Option<(Stream, NaiveDate)> = match (best_municipal, best_mr_green) {
        (None, None) => None,
        (Some(m), None) => Some(m),
        (None, Some(d)) => Some((Stream::MrGreen, d)),
        (Some((_, md)), Some(gd)) if gd < md => Some((Stream::MrGreen, gd)),
        (Some(m), Some(_)) => Some(m),
    };

    match best {
        Some((stream, date)) => {
            let core = format!(
                "The next collection is {label}, on {date_phrase}.",
                label = stream.english(),
                date_phrase = full_date_phrase(today, date),
            );
            if mr_green_failed && stream != Stream::MrGreen {
                format!("{core} I couldn't check Mr. Green just now.")
            } else {
                core
            }
        }
        None => {
            // Nothing answerable from any stream. Three sub-cases the
            // user can hit; pick the message that matches the actual
            // cause rather than fabricating a freshness date.
            let ack = if mr_green_failed {
                " I couldn't check Mr. Green just now."
            } else {
                ""
            };
            if let Some(last) = last_yaml_exhausted {
                let next_year = last.year() + 1;
                format!(
                    "I don't have collection dates after {last}. The waste calendar needs updating for {next_year}.{ack}",
                )
            } else if municipal_yaml_missing {
                format!("{prose}{ack}", prose = no_schedule_prose(today.year()))
            } else {
                // Only Mr. Green failed and there is no municipal
                // calendar context to anchor on — degrade cleanly.
                MR_GREEN_NETWORK_PROSE.to_string()
            }
        }
    }
}

fn render_is_on_weekday(
    stream: Stream,
    today: NaiveDate,
    weekday: Weekday,
    dates: &[NaiveDate],
) -> String {
    // First upcoming instance of the named weekday (today included).
    let mut day = today;
    let mut target: Option<NaiveDate> = None;
    for _ in 0..7 {
        if day.weekday() == weekday {
            target = Some(day);
            break;
        }
        day += Duration::days(1);
    }
    let target = target.expect("loop guarantees a target");
    let label = stream.english();
    let weekday_str = weekday_name(target);
    if dates.contains(&target) {
        format!(
            "Yes, {label} is on {weekday_str} the {ordinal}.",
            ordinal = ordinal(target.day()),
        )
    } else {
        // Name the actual next date for context.
        format!(
            "No, the next {label} date is {date_phrase}.",
            date_phrase = full_date_phrase(today, dates[0]),
        )
    }
}

fn render_count_month(stream: Stream, today: NaiveDate, dates: &[NaiveDate]) -> String {
    let month = today.month();
    let year = today.year();
    let in_month: Vec<NaiveDate> = dates
        .iter()
        .copied()
        .filter(|d| d.month() == month && d.year() == year)
        .collect();
    let label = stream.english();
    match in_month.len() {
        0 => format!("There are no more {label} pickups this month.",),
        1 => format!(
            "There is 1 {label} pickup this month: {date_phrase}.",
            date_phrase = full_date_phrase(today, in_month[0]),
        ),
        n => {
            let parts: Vec<String> = in_month
                .iter()
                .map(|d| full_date_phrase(today, *d))
                .collect();
            format!(
                "There are {n} {label} pickups this month: {list}.",
                list = join_with_and(&parts),
            )
        }
    }
}

fn join_with_and(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        2 => format!("{} and {}", items[0], items[1]),
        _ => {
            let head = items[..items.len() - 1].join(", ");
            format!("{head}, and {}", items[items.len() - 1])
        }
    }
}

/// Map a `LoadError` to the right user-facing message for `stream`.
/// Mr. Green network-class failures (Network/BadStatus/Decode/Empty)
/// always render the brand-specific failure message; YAML-exhausted
/// renders the "calendar needs updating" message; BadDateString is an
/// invariant violation and panics loudly.
fn render_load_error(stream: Stream, err: LoadError, today: NaiveDate) -> String {
    match err {
        LoadError::YamlExhausted { last_date, .. } => {
            let last = last_date.unwrap_or_else(|| today.with_day(31).unwrap_or(today));
            let next_year = last.year() + 1;
            format!(
                "I don't have collection dates after {last}. The waste calendar needs updating for {next_year}.",
            )
        }
        LoadError::YamlMissing if stream == Stream::MrGreen => {
            // Mr. Green unwired — render consistently with a network
            // failure rather than the YAML-flavour "no waste calendar"
            // message.
            MR_GREEN_NETWORK_PROSE.to_string()
        }
        LoadError::YamlMissing => no_schedule_prose(today.year()),
        LoadError::Network | LoadError::BadStatus(_) | LoadError::Decode | LoadError::Empty
            if stream == Stream::MrGreen =>
        {
            MR_GREEN_NETWORK_PROSE.to_string()
        }
        LoadError::Network | LoadError::BadStatus(_) | LoadError::Decode | LoadError::Empty => {
            // Shouldn't happen for municipal (YAML can't fail at
            // runtime), but if it does we degrade to the freshness-
            // failure message rather than expose internal state.
            no_schedule_prose(today.year())
        }
        LoadError::BadDateString(s) => panic!(
            "Mr. Green API returned an undecodable date string ({s:?}) — \
             this is an invariant violation, see mr_green_loader::parse_de_date",
        ),
    }
}

fn render_next_date(stream: Stream, today: NaiveDate, date: NaiveDate) -> String {
    let label = stream.english();
    if date == today {
        format!(
            "{label} collection is today, {weekday}.",
            label = capitalise(label),
            weekday = weekday_name(today),
        )
    } else if date == today + Duration::days(1) {
        format!(
            "{label} collection is tomorrow, {weekday} the {ordinal}.",
            label = capitalise(label),
            weekday = weekday_name(date),
            ordinal = ordinal(date.day()),
        )
    } else {
        format!(
            "{label} collection is {date_phrase}.",
            label = capitalise(label),
            date_phrase = future_date_phrase(today, date),
        )
    }
}

/// Full natural date phrase used for "is X tomorrow/today" negatives and
/// `next_any` ("…on Tuesday the 26th of May").
fn full_date_phrase(today: NaiveDate, date: NaiveDate) -> String {
    if date == today {
        format!("today, {}", weekday_name(today))
    } else if date == today + Duration::days(1) {
        format!(
            "tomorrow, {weekday} the {ordinal}",
            weekday = weekday_name(date),
            ordinal = ordinal(date.day()),
        )
    } else {
        future_date_phrase(today, date)
    }
}

/// Phrase for a future date: "next Thursday, the 2nd of July".
fn future_date_phrase(today: NaiveDate, date: NaiveDate) -> String {
    let days_off = (date - today).num_days();
    let lead = if (1..=7).contains(&days_off) {
        format!("next {}", weekday_name(date))
    } else {
        weekday_name(date).to_string()
    };
    format!(
        "{lead}, the {ordinal} of {month}",
        ordinal = ordinal(date.day()),
        month = month_name(date.month()),
    )
}

fn weekday_name(d: NaiveDate) -> &'static str {
    match d.weekday() {
        chrono::Weekday::Mon => "Monday",
        chrono::Weekday::Tue => "Tuesday",
        chrono::Weekday::Wed => "Wednesday",
        chrono::Weekday::Thu => "Thursday",
        chrono::Weekday::Fri => "Friday",
        chrono::Weekday::Sat => "Saturday",
        chrono::Weekday::Sun => "Sunday",
    }
}

fn month_name(m: u32) -> &'static str {
    match m {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
}

fn ordinal(day: u32) -> String {
    let suffix = match (day % 100, day % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{day}{suffix}")
}

fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::skills::mr_green_loader::{
        test_doubles::FakeMrGreenClient, MrGreenApiLoader, MrGreenClient,
    };
    use crate::waste_schedule::{EmbeddedYamlLoader, WasteSchedule};

    fn schedule() -> WasteSchedule {
        crate::waste_schedule::load_for_year(2026).expect("2026 schedule embedded")
    }

    /// YAML-only registry — Mr. Green queries return YamlMissing,
    /// which the render layer treats as the network-failure message
    /// for Mr. Green-specific intents.
    fn yaml_only_registry() -> StreamLoaderRegistry {
        StreamLoaderRegistry::new(Box::new(EmbeddedYamlLoader::new(Some(
            Arc::new(schedule()),
        ))))
    }

    /// Registry with a configurable Mr. Green client attached.
    fn registry_with_mr_green<C: MrGreenClient + 'static>(client: C) -> StreamLoaderRegistry {
        StreamLoaderRegistry::new(Box::new(EmbeddedYamlLoader::new(Some(
            Arc::new(schedule()),
        ))))
        .with_mr_green(Box::new(MrGreenApiLoader::new(client)))
    }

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

    // ── parse_intent ──

    #[test]
    fn parse_intent_cardboard_claims() {
        let i = parse_intent("when is the next cardboard collection?").unwrap();
        assert_eq!(i, WasteIntent::Next(Stream::Karton));
    }

    #[test]
    fn parse_intent_bin_day_maps_to_kehricht() {
        let i = parse_intent("when's the next bin day?").unwrap();
        assert_eq!(i, WasteIntent::Next(Stream::Kehricht));
    }

    #[test]
    fn parse_intent_german_karton() {
        let i = parse_intent("wann ist die nächste Kartonsammlung?").unwrap();
        assert_eq!(i, WasteIntent::Next(Stream::Karton));
    }

    #[test]
    fn parse_intent_is_tomorrow_yes_no() {
        let i = parse_intent("is cardboard tomorrow?").unwrap();
        assert_eq!(i, WasteIntent::IsTomorrow(Stream::Karton));
    }

    #[test]
    fn parse_intent_is_today_yes_no() {
        let i = parse_intent("is the paper collection today?").unwrap();
        assert_eq!(i, WasteIntent::IsToday(Stream::Papier));
    }

    #[test]
    fn parse_intent_next_any() {
        assert_eq!(
            parse_intent("what's the next collection"),
            Some(WasteIntent::NextAny)
        );
        assert_eq!(
            parse_intent("when is the next collection?"),
            Some(WasteIntent::NextAny)
        );
    }

    #[test]
    fn parse_intent_unrelated_questions_dont_claim() {
        // Per spec scenario: a bare time/date question must NOT claim.
        assert!(parse_intent("what time is it?").is_none());
        assert!(parse_intent("what's the date?").is_none());
        // Per spec: a bare "when is the next thing" without a stream noun
        // must NOT claim.
        assert!(parse_intent("when is the next thing?").is_none());
        // Weather utterance must not shadow.
        assert!(parse_intent("what's the weather like").is_none());
        // Timer.
        assert!(parse_intent("how long left on the timer").is_none());
        // BBC programme name that happens to contain ambiguous words.
        assert!(parse_intent("play the news").is_none());
    }

    #[test]
    fn parse_intent_ambiguous_tokens_without_collection_noun_dont_claim() {
        // These all contain an ambiguous stream token (paper, leaves,
        // trash, rubbish, bins) but no explicit waste-collection noun.
        // Tightened in response to the critic finding "next paper round
        // / when do the leaves fall / bio lessons".
        assert!(parse_intent("next paper round").is_none());
        assert!(parse_intent("what is the next paper episode").is_none());
        assert!(parse_intent("when do the leaves fall").is_none());
        assert!(parse_intent("the leaves are beautiful next week").is_none());
        assert!(parse_intent("when is trash tv next on").is_none());
        assert!(parse_intent("rubbish weather today").is_none());
        assert!(parse_intent("what are my bio lessons next term").is_none());
        // "bio" was removed from the vocab entirely.
        assert!(parse_intent("bio lessons next term").is_none());
    }

    #[test]
    fn parse_intent_ambiguous_tokens_with_collection_noun_do_claim() {
        // The same ambiguous tokens become claimable when an explicit
        // collection noun is present.
        assert_eq!(
            parse_intent("when is the next paper collection?"),
            Some(WasteIntent::Next(Stream::Papier))
        );
        assert_eq!(
            parse_intent("when is the next leaf collection?"),
            Some(WasteIntent::Next(Stream::Laub))
        );
        assert_eq!(
            parse_intent("when's the next rubbish pickup?"),
            Some(WasteIntent::Next(Stream::Kehricht))
        );
    }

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
            parse_intent(
                "Can I put the garbage out tonight, or does it have to wait until Tuesday?"
            ),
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

    #[test]
    fn parse_intent_long_tail_pickup_phrasing() {
        // "when do they pick up the cardboard" — the long-tail fallback
        // should still catch this when the leading regexes miss.
        let i = parse_intent("when do they pick up the cardboard").unwrap();
        assert_eq!(i, WasteIntent::Next(Stream::Karton));
    }

    // ── intent_from_tool_stream ──

    #[test]
    fn intent_from_tool_stream_maps_canonical_ids() {
        assert_eq!(
            intent_from_tool_stream("karton"),
            Some(WasteIntent::Next(Stream::Karton))
        );
        assert_eq!(intent_from_tool_stream("any"), Some(WasteIntent::NextAny));
        assert_eq!(intent_from_tool_stream("garbage"), None);
    }

    // ── Reply templates (Task 6.2 snapshot equivalents) ──

    #[test]
    fn renders_specific_stream_future_date() {
        let reg = yaml_only_registry();
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let prose = render_for_intent(WasteIntent::Next(Stream::Karton), today, &reg);
        // 2026-07-02 is a Thursday, more than 7 days out — no "next" prefix.
        assert!(prose.contains("Cardboard collection is Thursday"));
        assert!(prose.contains("the 2nd of July"));
    }

    #[test]
    fn renders_today_when_today_is_collection_day() {
        let reg = yaml_only_registry();
        // 2026-05-19 is a Tuesday — Kehricht collection day.
        let today = NaiveDate::from_ymd_opt(2026, 5, 19).unwrap();
        let prose = render_for_intent(WasteIntent::Next(Stream::Kehricht), today, &reg);
        assert!(prose.contains("today"));
        assert!(prose.contains("Tuesday"));
    }

    #[test]
    fn renders_tomorrow_when_tomorrow_is_collection_day() {
        let reg = yaml_only_registry();
        // 2026-05-20 (Wed). Next Kehricht is Friday 2026-05-22. That's
        // not "tomorrow" — but next Karton is 2026-05-21 (Thu), which
        // IS tomorrow.
        let today = NaiveDate::from_ymd_opt(2026, 5, 20).unwrap();
        let prose = render_for_intent(WasteIntent::Next(Stream::Karton), today, &reg);
        assert!(prose.contains("tomorrow"));
        assert!(prose.contains("Thursday"));
    }

    #[test]
    fn renders_next_any_picks_soonest() {
        let reg = yaml_only_registry();
        // 2026-05-18 (Mon). Next Kehricht is Tue 19 — that's the soonest
        // upcoming across streams.
        let today = NaiveDate::from_ymd_opt(2026, 5, 18).unwrap();
        let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
        assert!(prose.contains("refuse"), "got: {prose}");
        assert!(prose.contains("tomorrow"), "got: {prose}");
    }

    #[test]
    fn renders_freshness_failure() {
        let reg = yaml_only_registry();
        // Today is in 2027 but the schedule only covers 2026. The
        // "needs updating for" year MUST be 2027 (the year after the
        // last covered date 2026-12-31), not 2028. See critic-blocking
        // #1 — the bug was computing the year from `today` instead of
        // `last_covered`.
        let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
        let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
        assert!(prose.starts_with("I don't have collection dates after"));
        assert!(
            prose.contains("2027"),
            "freshness-failure prose must name the year-after-last \
             ({prose})"
        );
        assert!(
            !prose.contains("2028"),
            "freshness-failure must not skip a year ({prose})"
        );
    }

    #[test]
    fn freshness_failure_text_matches_spec_scenario() {
        // Spec scenario "Karton — past end of year":
        //   today=2027-01-05, only 2026 calendar embedded
        //   → "I don't have collection dates after 2026-12-10.
        //      The waste calendar needs updating for 2027."
        let reg = yaml_only_registry();
        let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
        let prose = render_for_intent(WasteIntent::Next(Stream::Papier), today, &reg);
        assert!(
            prose.contains("2026-12-10"),
            "Papier last-covered date should be named: {prose}"
        );
        assert!(
            prose.contains("updating for 2027"),
            "Spec scenario wording: {prose}"
        );
    }

    #[test]
    fn renders_is_tomorrow_yes() {
        let reg = yaml_only_registry();
        // 2026-05-20 (Wed); tomorrow is 2026-05-21 = next Karton.
        let today = NaiveDate::from_ymd_opt(2026, 5, 20).unwrap();
        let prose = render_for_intent(WasteIntent::IsTomorrow(Stream::Karton), today, &reg);
        assert!(prose.starts_with("Yes, cardboard"));
        assert!(prose.contains("tomorrow"));
    }

    #[test]
    fn renders_is_tomorrow_no_with_next_date() {
        let reg = yaml_only_registry();
        // 2026-05-20 (Wed); next Papier is 2026-05-28 (Thu) — not tomorrow.
        let today = NaiveDate::from_ymd_opt(2026, 5, 20).unwrap();
        let prose = render_for_intent(WasteIntent::IsTomorrow(Stream::Papier), today, &reg);
        assert!(prose.starts_with("No, paper"));
        assert!(prose.contains("28th of May"));
    }

    #[test]
    fn ordinal_handles_teens_correctly() {
        assert_eq!(ordinal(1), "1st");
        assert_eq!(ordinal(2), "2nd");
        assert_eq!(ordinal(3), "3rd");
        assert_eq!(ordinal(4), "4th");
        assert_eq!(ordinal(11), "11th");
        assert_eq!(ordinal(12), "12th");
        assert_eq!(ordinal(13), "13th");
        assert_eq!(ordinal(21), "21st");
        assert_eq!(ordinal(22), "22nd");
        assert_eq!(ordinal(23), "23rd");
    }

    #[test]
    fn skill_id_is_waste_collection() {
        assert_eq!(WasteCollectionSkill::new().id(), "waste-collection");
    }

    #[test]
    fn via_attribution_distinguishes_regex_from_picker() {
        // The regex `claim()` impl stamps `diagnostic = "waste-collection"`.
        // dispatch() reads that stamp to attribute the activation row
        // correctly. Without the stamp the router picked this skill
        // (e.g. via the picker), so via=Llm.
        let regex_claim = Claim::empty().with_diagnostic("waste-collection");
        assert_eq!(via_from_claim(&regex_claim), IntentVia::Regex);
        let picker_claim = Claim::empty();
        assert_eq!(via_from_claim(&picker_claim), IntentVia::Llm);
        // A different diagnostic (defensive — shouldn't happen in
        // practice) is treated as picker-routed.
        let other = Claim::empty().with_diagnostic("something-else");
        assert_eq!(via_from_claim(&other), IntentVia::Llm);
    }

    #[test]
    fn no_schedule_prose_names_the_year() {
        let prose = no_schedule_prose(2099);
        assert!(prose.contains("2099"));
        assert!(prose.contains("needs updating"));
    }

    // ── Mr. Green claim/vocab (task 5.1, 5.4) ──

    #[test]
    fn parse_intent_mr_green_next_day_claims_as_mr_green() {
        // Spec scenario: "when is the next Mr Green day?" → Next(MrGreen).
        assert_eq!(
            parse_intent("when is the next Mr Green day?"),
            Some(WasteIntent::Next(Stream::MrGreen))
        );
        // Variant brand-name forms.
        assert_eq!(
            parse_intent("when is the next mister green collection?"),
            Some(WasteIntent::Next(Stream::MrGreen))
        );
        assert_eq!(
            parse_intent("when's the next mr. green pickup?"),
            Some(WasteIntent::Next(Stream::MrGreen))
        );
    }

    #[test]
    fn parse_intent_mr_green_is_on_weekday_claims_as_is_on_weekday() {
        // Spec scenario: "is it Mr Green day on Monday?" → IsOnWeekday(MrGreen, Mon).
        assert_eq!(
            parse_intent("is it Mr Green day on Monday?"),
            Some(WasteIntent::IsOnWeekday(Stream::MrGreen, Weekday::Mon))
        );
        assert_eq!(
            parse_intent("is Tuesday a Mr Green day?"),
            Some(WasteIntent::IsOnWeekday(Stream::MrGreen, Weekday::Tue))
        );
    }

    #[test]
    fn parse_intent_mr_green_de_phrasing() {
        // Spec scenario: "wann ist die nächste Mr Green Abholung?" → Next(MrGreen).
        assert_eq!(
            parse_intent("wann ist die nächste Mr Green Abholung?"),
            Some(WasteIntent::Next(Stream::MrGreen))
        );
    }

    // ── Count-month (tasks 4.4, 5.2, 5.4) ──

    #[test]
    fn parse_intent_count_month_mr_green_claims() {
        assert_eq!(
            parse_intent("how many Mr Green days this month?"),
            Some(WasteIntent::CountInMonth(Stream::MrGreen))
        );
    }

    #[test]
    fn parse_intent_count_month_cardboard_claims() {
        // Spec scenario: count-month for municipal stream — cardboard.
        assert_eq!(
            parse_intent("how many cardboard pickups this month?"),
            Some(WasteIntent::CountInMonth(Stream::Karton))
        );
        assert_eq!(
            parse_intent("how many paper collections this month?"),
            Some(WasteIntent::CountInMonth(Stream::Papier))
        );
    }

    #[test]
    fn parse_intent_count_month_de_phrasing_claims() {
        assert_eq!(
            parse_intent("wie viele Mr Green Tage diesen Monat?"),
            Some(WasteIntent::CountInMonth(Stream::MrGreen))
        );
    }

    // ── Cross-stream pickup phrasing (task 5.3, 5.5) ──

    #[test]
    fn parse_intent_cross_stream_pickup_routes_to_next_any() {
        // Spec scenario: "what's the next pickup?" (no brand, no stream
        // noun) MUST resolve to NextAny — NOT MrGreen.
        assert_eq!(
            parse_intent("what's the next pickup?"),
            Some(WasteIntent::NextAny)
        );
        assert_eq!(
            parse_intent("when is the next pickup?"),
            Some(WasteIntent::NextAny)
        );
        // The legacy "collection" form still routes to NextAny.
        assert_eq!(
            parse_intent("what's the next collection?"),
            Some(WasteIntent::NextAny)
        );
    }

    #[test]
    fn intent_from_tool_stream_maps_mr_green() {
        assert_eq!(
            intent_from_tool_stream("mr_green"),
            Some(WasteIntent::Next(Stream::MrGreen))
        );
    }

    // ── Count-month rendering shapes (task 4.3, 4.4) ──

    #[tokio::test(flavor = "multi_thread")]
    async fn renders_count_month_single_for_mr_green() {
        // One Mr. Green date in current month → "There is 1 ...".
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
            NaiveDate::from_ymd_opt(2026, 5, 30).unwrap(),
            NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
        ]));
        let prose = render_for_intent(WasteIntent::CountInMonth(Stream::MrGreen), today, &reg);
        assert!(
            prose.starts_with("There is 1 Mr. Green pickup this month"),
            "got: {prose}"
        );
        assert!(prose.contains("Saturday"), "got: {prose}");
        assert!(prose.contains("30th"), "got: {prose}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn renders_count_month_multi_for_mr_green() {
        // Two May dates.
        let today = NaiveDate::from_ymd_opt(2026, 5, 14).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
            NaiveDate::from_ymd_opt(2026, 5, 16).unwrap(),
            NaiveDate::from_ymd_opt(2026, 5, 30).unwrap(),
            NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
        ]));
        let prose = render_for_intent(WasteIntent::CountInMonth(Stream::MrGreen), today, &reg);
        assert!(
            prose.starts_with("There are 2 Mr. Green pickups this month"),
            "got: {prose}"
        );
        assert!(prose.contains("16th"));
        assert!(prose.contains("30th"));
        assert!(
            prose.contains(" and "),
            "list must use ` and ` separator: {prose}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn renders_count_month_zero_for_mr_green() {
        // No more May dates.
        let today = NaiveDate::from_ymd_opt(2026, 5, 31).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
            NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
        ]));
        let prose = render_for_intent(WasteIntent::CountInMonth(Stream::MrGreen), today, &reg);
        assert_eq!(prose, "There are no more Mr. Green pickups this month.");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn renders_count_month_failure_for_mr_green() {
        // Network failure is distinct from zero — user MUST hear the
        // brand-specific failure prose, never "no more pickups".
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::Network));
        let prose = render_for_intent(WasteIntent::CountInMonth(Stream::MrGreen), today, &reg);
        assert_eq!(prose, MR_GREEN_NETWORK_PROSE);
    }

    #[test]
    fn renders_count_month_for_municipal_cardboard() {
        // Karton dates in 2026: 2026-07-02 is the next after 2026-05-23.
        // No karton in May 2026 from that date → 0 in current month.
        // Use a date in July to get 1.
        let today = NaiveDate::from_ymd_opt(2026, 7, 1).unwrap();
        let reg = yaml_only_registry();
        let prose = render_for_intent(WasteIntent::CountInMonth(Stream::Karton), today, &reg);
        assert!(prose.contains("cardboard"), "got: {prose}");
        // 2026-07-02 is in July.
        assert!(prose.contains("2nd"), "got: {prose}");
    }

    // ── Mr. Green dispatch + failure isolation (tasks 3.4, 6.1, 6.2, 6.3, 8.1, 8.2) ──

    #[tokio::test(flavor = "multi_thread")]
    async fn renders_mr_green_next_with_live_dates() {
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
            NaiveDate::from_ymd_opt(2026, 5, 30).unwrap(),
            NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
        ]));
        let prose = render_for_intent(WasteIntent::Next(Stream::MrGreen), today, &reg);
        assert!(prose.starts_with("Mr. Green collection is"), "got: {prose}");
        assert!(prose.contains("Saturday"), "got: {prose}");
        assert!(prose.contains("30th"), "got: {prose}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn renders_mr_green_is_on_weekday_yes() {
        // Today is Monday 2026-05-25; next Saturday is 2026-05-30,
        // which IS in the fixture Mr. Green date list. Spec scenario:
        // "is Mr Green day on Saturday?" with a matching upcoming
        // Saturday → "yes" naming that Saturday's date.
        let today = NaiveDate::from_ymd_opt(2026, 5, 25).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
            NaiveDate::from_ymd_opt(2026, 5, 30).unwrap(),
            NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
        ]));
        let prose = render_for_intent(
            WasteIntent::IsOnWeekday(Stream::MrGreen, Weekday::Sat),
            today,
            &reg,
        );
        assert!(prose.starts_with("Yes"), "got: {prose}");
        assert!(prose.contains("Saturday"), "got: {prose}");
        assert!(prose.contains("30th"), "got: {prose}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn renders_mr_green_is_on_weekday_no() {
        // Next Wednesday from 2026-05-23 is 2026-05-27; not a Mr. Green
        // date.
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
            NaiveDate::from_ymd_opt(2026, 5, 30).unwrap(),
        ]));
        let prose = render_for_intent(
            WasteIntent::IsOnWeekday(Stream::MrGreen, Weekday::Wed),
            today,
            &reg,
        );
        assert!(prose.starts_with("No"), "got: {prose}");
        assert!(prose.contains("30th"), "got: {prose}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn renders_mr_green_network_failure_specific_query() {
        // Spec scenario "Mr. Green — network timeout": the reply names
        // no date and uses the brand-specific failure message.
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::Network));
        let prose = render_for_intent(WasteIntent::Next(Stream::MrGreen), today, &reg);
        assert_eq!(prose, MR_GREEN_NETWORK_PROSE);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn renders_mr_green_bad_status_uses_same_failure_message() {
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::BadStatus(500)));
        let prose = render_for_intent(WasteIntent::Next(Stream::MrGreen), today, &reg);
        assert_eq!(prose, MR_GREEN_NETWORK_PROSE);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cardboard_unaffected_by_mr_green_failure() {
        // Spec scenario "Failure isolation": cardboard answers normally
        // when Mr. Green is unreachable.
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::Network));
        let prose = render_for_intent(WasteIntent::Next(Stream::Karton), today, &reg);
        assert!(prose.starts_with("Cardboard collection"), "got: {prose}");
        assert!(!prose.contains("Mr. Green"), "got: {prose}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn next_any_appends_mr_green_failure_ack() {
        // Spec scenario "next_any — Mr. Green API failure with municipal
        // data available": names soonest municipal date and adds the
        // "couldn't check Mr. Green" ack.
        let today = NaiveDate::from_ymd_opt(2026, 5, 18).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_error(LoadError::Network));
        let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
        // Soonest municipal on 2026-05-18 is Kehricht (Tue 2026-05-19).
        assert!(prose.contains("refuse"), "got: {prose}");
        assert!(prose.contains("Mr. Green"), "ack missing: {prose}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn next_any_picks_mr_green_when_soonest() {
        // Mr. Green 2026-05-19 is sooner than Karton 2026-07-02 and the
        // closest municipal (Kehricht Tue 2026-05-19). Today is 2026-05-18,
        // Kehricht next is 2026-05-19 same as Mr. Green. Municipal wins
        // tie per the `Some(m), Some(_)` arm. Tighten Mr. Green to
        // 2026-05-18 (today) to ensure Mr. Green wins.
        let today = NaiveDate::from_ymd_opt(2026, 5, 18).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
            NaiveDate::from_ymd_opt(2026, 5, 18).unwrap(),
        ]));
        let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
        assert!(prose.contains("Mr. Green"), "got: {prose}");
        assert!(!prose.contains("couldn't check"), "got: {prose}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn next_any_yaml_missing_plus_mr_green_failure_uses_no_schedule_prose() {
        // Compound failure mode (covered by critic finding): no
        // embedded YAML for the current year AND Mr. Green is down.
        // The user MUST hear the no-calendar message PLUS the
        // Mr. Green ack — never a fabricated freshness date.
        let yaml_missing = EmbeddedYamlLoader::new(None);
        let reg = StreamLoaderRegistry::new(Box::new(yaml_missing)).with_mr_green(Box::new(
            MrGreenApiLoader::new(FakeMrGreenClient::with_error(LoadError::Network)),
        ));
        let today = NaiveDate::from_ymd_opt(2099, 6, 15).unwrap();
        let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
        assert!(
            prose.contains("don't have a waste calendar"),
            "got: {prose}"
        );
        assert!(
            prose.contains("Mr. Green"),
            "Mr. Green ack missing: {prose}"
        );
        assert!(
            !prose.contains("collection dates after"),
            "must not fabricate a freshness date: {prose}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn next_any_yaml_exhausted_falls_through_to_mr_green() {
        // Spec scenario "next_any — all municipal streams exhausted but
        // Mr. Green is current": reply names the Mr. Green date and does
        // NOT emit the YAML-exhausted message.
        let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
        let reg = registry_with_mr_green(FakeMrGreenClient::with_dates(vec![
            NaiveDate::from_ymd_opt(2027, 1, 10).unwrap(),
        ]));
        let prose = render_for_intent(WasteIntent::NextAny, today, &reg);
        assert!(prose.contains("Mr. Green"), "got: {prose}");
        assert!(!prose.contains("needs updating"), "got: {prose}");
    }

    // ── Non-claim regression (task 5.5) ──

    #[test]
    fn bare_next_pickup_does_not_resolve_to_mr_green() {
        // CRITICAL: brand-name-less generic queries MUST NOT resolve as
        // MrGreen. They must resolve to NextAny (cross-stream).
        match parse_intent("when is the next pickup?") {
            Some(WasteIntent::NextAny) => (),
            other => panic!("expected NextAny, got {other:?}"),
        }
        match parse_intent("what's the next pickup?") {
            Some(WasteIntent::NextAny) => (),
            other => panic!("expected NextAny, got {other:?}"),
        }
        // "when is the next collection?" — same shape, legacy form.
        match parse_intent("when is the next collection?") {
            Some(WasteIntent::NextAny) => (),
            other => panic!("expected NextAny, got {other:?}"),
        }
    }

    #[test]
    fn waste_scoped_tool_list_is_exactly_waste_collection_query() {
        let tools = waste_collection_tools();
        let names: Vec<String> = tools
            .iter()
            .filter_map(|t| {
                t.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|n| n.as_str())
                    .map(|s| s.to_string())
            })
            .collect();
        assert_eq!(names, vec!["waste_collection_query".to_string()]);
        let serialised = serde_json::to_string(&tools).expect("serialise");
        for forbidden in [
            "play_live_radio",
            "play_audio",
            "search_bbc_sounds",
            "playback_control",
            "now_playing",
            "start_timer",
            "weather_query",
            "calculate",
            "convert",
        ] {
            assert!(
                !serialised.contains(forbidden),
                "waste scoped tool list leaked tool name `{forbidden}`"
            );
        }
    }
}
