//! Küsnacht waste-collection calendar: types, loader, and the pure
//! date-arithmetic resolver.
//!
//! Data is hand-curated, year-stamped YAML embedded via `include_str!`
//! (see `data/waste/kuesnacht_YYYY.yaml`). One file per calendar year.
//! Two spikes against gemma4:e4b established that the local LLM cannot
//! be trusted for either calendar QA or PDF extraction — the only
//! pieces here that touch the schedule are deterministic.
//!
//! The resolver is pure: it takes `today: NaiveDate`, a `Stream`, and a
//! borrowed `WasteSchedule`, and returns the next collection date (or a
//! `FreshnessFailure` when today is past everything the YAML can answer
//! for). No I/O, no globals — easy to unit-test against frozen dates.

use chrono::{Datelike, Duration, NaiveDate, Weekday};
use serde::Deserialize;

/// One waste stream the household cares about. Stream identifiers use
/// the German municipal name so the YAML keys, the resolver, and the
/// vocab table all use the same canonical form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stream {
    Karton,
    Papier,
    Christbaum,
    SonderabfallKuesnacht,
    Kehricht,
    Gruengut,
    Laub,
    /// Private biweekly recycling pickup (Mr. Green Home Plus). Dates
    /// are fetched per-ask from the Mr. Green API by
    /// `MrGreenApiLoader`; `WasteSchedule` itself has no data for this
    /// stream (any YAML-side call returns a freshness failure).
    MrGreen,
}

impl Stream {
    /// Canonical kebab/snake id used in spoken replies and diagnostics.
    pub fn id(self) -> &'static str {
        match self {
            Stream::Karton => "karton",
            Stream::Papier => "papier",
            Stream::Christbaum => "christbaum",
            Stream::SonderabfallKuesnacht => "sonderabfall_kuesnacht",
            Stream::Kehricht => "kehricht",
            Stream::Gruengut => "gruengut",
            Stream::Laub => "laub",
            Stream::MrGreen => "mr_green",
        }
    }

    /// English label used in spoken replies (British English).
    pub fn english(self) -> &'static str {
        match self {
            Stream::Karton => "cardboard",
            Stream::Papier => "paper",
            Stream::Christbaum => "Christmas tree",
            Stream::SonderabfallKuesnacht => "household hazardous waste",
            Stream::Kehricht => "refuse",
            Stream::Gruengut => "green waste",
            Stream::Laub => "leaves",
            Stream::MrGreen => "Mr. Green",
        }
    }

    /// Iterate every stream — used by `next_any` and the constraint tests.
    /// `Stream::MrGreen` is included so `next_any` considers private
    /// pickup dates alongside municipal ones.
    pub fn all() -> &'static [Stream] {
        &[
            Stream::Karton,
            Stream::Papier,
            Stream::Christbaum,
            Stream::SonderabfallKuesnacht,
            Stream::Kehricht,
            Stream::Gruengut,
            Stream::Laub,
            Stream::MrGreen,
        ]
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct WasteSchedule {
    pub municipality: String,
    pub year: i32,
    #[serde(default)]
    pub karton: Vec<NaiveDate>,
    #[serde(default)]
    pub papier: Vec<NaiveDate>,
    #[serde(default)]
    pub christbaum: Vec<NaiveDate>,
    #[serde(default)]
    pub sonderabfall_kuesnacht: Vec<NaiveDate>,
    pub kehricht: KehrichtRule,
    pub gruengut: GruengutRule,
    pub laub: LaubRule,
}

/// "Every <weekdays>, except these holiday Ausfalltage."
#[derive(Debug, Clone, Deserialize)]
pub struct KehrichtRule {
    pub weekdays: Vec<WeekdayName>,
    #[serde(default)]
    pub skipped: Vec<NaiveDate>,
}

/// "Every <weekly_weekday> in <weekly_months>; otherwise pick from
/// <winter_dates>." Winter biweekly dates are listed explicitly because
/// the document does that — and the cadence wraps year boundaries.
#[derive(Debug, Clone, Deserialize)]
pub struct GruengutRule {
    pub weekly_months: Vec<u32>,
    pub weekly_weekday: WeekdayName,
    #[serde(default)]
    pub winter_dates: Vec<NaiveDate>,
}

/// "Every Grüngut day inside `window`" — Laub piggy-backs on the Grüngut
/// schedule but only during the leaf-collection window.
#[derive(Debug, Clone, Deserialize)]
pub struct LaubRule {
    pub window: LaubWindow,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LaubWindow {
    pub start: NaiveDate,
    pub end: NaiveDate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WeekdayName {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl WeekdayName {
    pub fn to_chrono(self) -> Weekday {
        match self {
            WeekdayName::Mon => Weekday::Mon,
            WeekdayName::Tue => Weekday::Tue,
            WeekdayName::Wed => Weekday::Wed,
            WeekdayName::Thu => Weekday::Thu,
            WeekdayName::Fri => Weekday::Fri,
            WeekdayName::Sat => Weekday::Sat,
            WeekdayName::Sun => Weekday::Sun,
        }
    }
}

/// Embedded YAMLs, one per calendar year. Add a new row when a new
/// year's YAML is committed.
pub(crate) const EMBEDDED: &[(i32, &str)] = &[
    (2026, include_str!("../data/waste/kuesnacht_2026.yaml")),
    (2027, include_str!("../data/waste/kuesnacht_2027.yaml")),
];

/// Pick the embedded YAML matching `year`. Returns `None` if no embedded
/// schedule covers that year — the skill replies with the freshness
/// failure on every query in that case (see [`crate::skills::waste_collection`]).
pub fn load_for_year(year: i32) -> Option<WasteSchedule> {
    let (_, yaml) = EMBEDDED.iter().find(|(y, _)| *y == year)?;
    Some(parse_embedded_schedule(yaml, year))
}

/// Parse one embedded YAML for `year`, panicking on a parse failure or
/// a year mismatch. Split out of [`load_for_year`] so tests can feed it
/// a malformed document; production only calls it via `load_for_year`.
#[doc(hidden)]
pub fn parse_embedded_schedule(yaml: &str, year: i32) -> WasteSchedule {
    // Per the spec: "Malformed YAML — the build or startup MUST fail
    // loud; a malformed schedule MUST NOT be silently treated as
    // empty." `expect` is right here — the YAML is `include_str!`'d, so
    // any parse failure is a build-time invariant violation surfaced
    // at orchestrator boot.
    let schedule: WasteSchedule = serde_yaml::from_str(yaml)
        .expect("embedded waste schedule YAML failed to parse — fix the data file");
    if schedule.year != year {
        panic!(
            "embedded waste schedule year mismatch: requested {year}, file declares {}",
            schedule.year
        );
    }
    schedule
}

/// Resolver failure: today is past the last date this schedule can
/// answer for. Carries the last covered date so the spoken reply can
/// name it ("I don't have collection dates after 2026-12-10. The waste
/// calendar needs updating for 2027.").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreshnessFailure {
    pub last_covered: Option<NaiveDate>,
    pub stream: Option<Stream>,
}

impl WasteSchedule {
    /// Soonest upcoming date for `stream` on or after `today`. Errors
    /// when today is past everything the YAML lists for that stream.
    pub fn next_date_for(
        &self,
        stream: Stream,
        today: NaiveDate,
    ) -> Result<NaiveDate, FreshnessFailure> {
        match stream {
            Stream::Karton => first_on_or_after(&self.karton, today)
                .ok_or_else(|| freshness(self.karton.last().copied(), stream)),
            Stream::Papier => first_on_or_after(&self.papier, today)
                .ok_or_else(|| freshness(self.papier.last().copied(), stream)),
            Stream::Christbaum => first_on_or_after(&self.christbaum, today)
                .ok_or_else(|| freshness(self.christbaum.last().copied(), stream)),
            Stream::SonderabfallKuesnacht => first_on_or_after(&self.sonderabfall_kuesnacht, today)
                .ok_or_else(|| freshness(self.sonderabfall_kuesnacht.last().copied(), stream)),
            Stream::Kehricht => self.next_kehricht(today),
            Stream::Gruengut => self.next_gruengut(today),
            Stream::Laub => self.next_laub(today),
            // YAML has no Mr. Green data — that stream is routed to the
            // live API by `StreamLoaderRegistry`. Calls that land here
            // (e.g. `next_any` iterating every stream) report a freshness
            // failure with no last-covered date, which `next_any` then
            // silently drops in favour of the next eligible stream.
            Stream::MrGreen => Err(freshness(None, Stream::MrGreen)),
        }
    }

    /// Soonest upcoming date across every stream. Used for "what's the
    /// next collection?".
    ///
    /// Production dispatch now goes through `StreamLoaderRegistry` +
    /// `render_next_any` (in `skills::waste_collection`) so it can
    /// fold in Mr. Green and isolate per-stream failures. This method
    /// is retained for the YAML-only unit tests that pinned the
    /// municipal cross-stream behaviour before the registry refactor.
    pub fn next_any(&self, today: NaiveDate) -> Result<(Stream, NaiveDate), FreshnessFailure> {
        let mut best: Option<(Stream, NaiveDate)> = None;
        for &s in Stream::all() {
            if let Ok(d) = self.next_date_for(s, today) {
                best = Some(match best {
                    None => (s, d),
                    Some((_bs, bd)) if d < bd => (s, d),
                    Some(cur) => cur,
                });
            }
        }
        best.ok_or(FreshnessFailure {
            last_covered: self.year_end_or_last(),
            stream: None,
        })
    }

    fn next_kehricht(&self, today: NaiveDate) -> Result<NaiveDate, FreshnessFailure> {
        let weekdays: Vec<Weekday> = self
            .kehricht
            .weekdays
            .iter()
            .map(|w| w.to_chrono())
            .collect();
        let last = self.year_end_of_schedule();
        let mut day = today;
        while day <= last {
            if weekdays.contains(&day.weekday()) && !self.kehricht.skipped.contains(&day) {
                return Ok(day);
            }
            day += Duration::days(1);
        }
        Err(freshness(Some(last), Stream::Kehricht))
    }

    fn next_gruengut(&self, today: NaiveDate) -> Result<NaiveDate, FreshnessFailure> {
        let last = self.year_end_of_schedule();
        let mut day = today;
        while day <= last {
            if self.is_gruengut_day(day) {
                return Ok(day);
            }
            day += Duration::days(1);
        }
        Err(freshness(Some(last), Stream::Gruengut))
    }

    fn next_laub(&self, today: NaiveDate) -> Result<NaiveDate, FreshnessFailure> {
        let window_start = self.laub.window.start;
        let window_end = self.laub.window.end;
        let mut day = if today < window_start {
            window_start
        } else {
            today
        };
        while day <= window_end {
            if self.is_gruengut_day(day) {
                return Ok(day);
            }
            day += Duration::days(1);
        }
        Err(freshness(Some(window_end), Stream::Laub))
    }

    /// Is `day` a Grüngut collection day per the configured rule?
    /// March–November: every configured weekday.
    /// Jan / Feb / Dec: the dates listed in `winter_dates` only.
    fn is_gruengut_day(&self, day: NaiveDate) -> bool {
        let month = day.month();
        if self.gruengut.weekly_months.contains(&month) {
            day.weekday() == self.gruengut.weekly_weekday.to_chrono()
        } else {
            self.gruengut.winter_dates.contains(&day)
        }
    }

    /// Schedule horizon — Dec 31 of the schedule's year. A single-year
    /// schedule never crosses years; `EmbeddedYamlLoader` does that.
    fn year_end_of_schedule(&self) -> NaiveDate {
        NaiveDate::from_ymd_opt(self.year, 12, 31).expect("Dec 31 always exists")
    }

    fn year_end_or_last(&self) -> Option<NaiveDate> {
        Some(self.year_end_of_schedule())
    }
}

fn first_on_or_after(list: &[NaiveDate], today: NaiveDate) -> Option<NaiveDate> {
    list.iter().copied().find(|d| *d >= today)
}

fn freshness(last_covered: Option<NaiveDate>, stream: Stream) -> FreshnessFailure {
    FreshnessFailure {
        last_covered,
        stream: Some(stream),
    }
}

// ── StreamLoader abstraction ────────────────────────────────────────────
//
// Per-stream data sources behind one trait. Municipal streams come from
// the embedded YAML (`EmbeddedYamlLoader`); Mr. Green comes from the
// live API (`crate::skills::mr_green_loader::MrGreenApiLoader`). The
// `StreamLoaderRegistry` dispatches by `Stream` variant so the dispatch
// handler can ask for "dates for stream X" without caring which source
// answers.
//
// Returning a `Vec<NaiveDate>` rather than a single next-date keeps the
// trait uniform for the count-month intent ("how many <stream> days
// this month?") — the caller filters by month and counts.

/// Failure surface for a `StreamLoader`. The variants distinguish
/// recoverable per-source failures (YAML horizon vs. Mr. Green network)
/// from invariant violations (`BadDateString` — never reaches the user;
/// surfaces as a loud test failure).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// Today is past everything the YAML can answer for this stream.
    /// `last_date` is the last collection date the YAML knows about (or
    /// the rule-based horizon for Kehricht/Gruengut/Laub).
    YamlExhausted {
        stream: Stream,
        last_date: Option<NaiveDate>,
    },
    /// No embedded YAML covers the current calendar year — the
    /// orchestrator logged a warn at boot.
    YamlMissing,
    /// Mr. Green API request failed at the transport level (timeout,
    /// DNS, connection refused, …).
    Network,
    /// Mr. Green API returned a non-2xx status code.
    BadStatus(u16),
    /// Mr. Green API response body did not deserialize into the
    /// expected schema, or the German date strings failed to parse.
    Decode,
    /// Mr. Green API returned `success: true` with an empty `data`
    /// array (or an entry with no dates). Surfaced as the user-facing
    /// network-failure message — we don't pretend this means "no
    /// pickups".
    Empty,
    /// A German date string from the Mr. Green response did not match
    /// any of the 12 expected month names. Invariant violation: must
    /// never reach the user; surfaces as a loud test failure.
    BadDateString(String),
}

/// Per-stream date source. Returns every scheduled date for `stream`
/// on or after `today`, in ascending order, up to the source's
/// horizon. Empty results are encoded as `LoadError` — never `Ok(vec![])`.
pub trait StreamLoader: Send + Sync {
    fn dates(&self, stream: Stream, today: NaiveDate) -> Result<Vec<NaiveDate>, LoadError>;
}

impl WasteSchedule {
    /// Every scheduled date for `stream` on or after `today`, in
    /// ascending order, up to the schedule horizon (Dec 31 of the
    /// schedule's year, or the Laub window end). Empty when today is
    /// past everything the YAML knows for the stream.
    ///
    /// Used by `EmbeddedYamlLoader::dates` (count-month and next-date
    /// dispatch) — distinct from the legacy [`Self::next_date_for`] /
    /// [`Self::next_any`] which return only the soonest date.
    pub fn upcoming_dates_for(&self, stream: Stream, today: NaiveDate) -> Vec<NaiveDate> {
        match stream {
            Stream::Karton => self
                .karton
                .iter()
                .copied()
                .filter(|d| *d >= today)
                .collect(),
            Stream::Papier => self
                .papier
                .iter()
                .copied()
                .filter(|d| *d >= today)
                .collect(),
            Stream::Christbaum => self
                .christbaum
                .iter()
                .copied()
                .filter(|d| *d >= today)
                .collect(),
            Stream::SonderabfallKuesnacht => self
                .sonderabfall_kuesnacht
                .iter()
                .copied()
                .filter(|d| *d >= today)
                .collect(),
            Stream::Kehricht => self.enumerate_kehricht(today),
            Stream::Gruengut => self.enumerate_gruengut(today),
            Stream::Laub => self.enumerate_laub(today),
            // YAML has no Mr. Green data.
            Stream::MrGreen => Vec::new(),
        }
    }

    /// Schedule horizon for `stream` — used to populate
    /// `LoadError::YamlExhausted::last_date` when no upcoming dates
    /// remain. For static-list streams the horizon is the last listed
    /// date; for rule-based streams it is Dec 31 of the schedule year
    /// (or the Laub window end).
    pub fn horizon_for(&self, stream: Stream) -> Option<NaiveDate> {
        match stream {
            Stream::Karton => self.karton.last().copied(),
            Stream::Papier => self.papier.last().copied(),
            Stream::Christbaum => self.christbaum.last().copied(),
            Stream::SonderabfallKuesnacht => self.sonderabfall_kuesnacht.last().copied(),
            Stream::Kehricht | Stream::Gruengut => Some(self.year_end_of_schedule()),
            Stream::Laub => Some(self.laub.window.end),
            Stream::MrGreen => None,
        }
    }

    fn enumerate_kehricht(&self, today: NaiveDate) -> Vec<NaiveDate> {
        let weekdays: Vec<Weekday> = self
            .kehricht
            .weekdays
            .iter()
            .map(|w| w.to_chrono())
            .collect();
        let last = self.year_end_of_schedule();
        let mut out = Vec::new();
        let mut day = today;
        while day <= last {
            if weekdays.contains(&day.weekday()) && !self.kehricht.skipped.contains(&day) {
                out.push(day);
            }
            day += Duration::days(1);
        }
        out
    }

    fn enumerate_gruengut(&self, today: NaiveDate) -> Vec<NaiveDate> {
        let last = self.year_end_of_schedule();
        let mut out = Vec::new();
        let mut day = today;
        while day <= last {
            if self.is_gruengut_day(day) {
                out.push(day);
            }
            day += Duration::days(1);
        }
        out
    }

    fn enumerate_laub(&self, today: NaiveDate) -> Vec<NaiveDate> {
        let window_start = self.laub.window.start;
        let window_end = self.laub.window.end;
        let mut day = if today < window_start {
            window_start
        } else {
            today
        };
        let mut out = Vec::new();
        while day <= window_end {
            if self.is_gruengut_day(day) {
                out.push(day);
            }
            day += Duration::days(1);
        }
        out
    }
}

/// Dispatches each `Stream` to its configured loader. Construction is
/// builder-style: start with the YAML loader (always present), then
/// `with_mr_green` to attach the live-API loader once it's available.
/// A registry with no Mr. Green loader configured reports
/// `LoadError::YamlMissing` for Mr. Green queries — that's the same
/// signal the orchestrator uses for "no source for this stream", and
/// the dispatch layer renders it as the network-failure message.
pub struct StreamLoaderRegistry {
    yaml: Box<dyn StreamLoader>,
    mr_green: Option<Box<dyn StreamLoader>>,
    fixed_today: Option<NaiveDate>,
}

impl StreamLoaderRegistry {
    pub fn new(yaml: Box<dyn StreamLoader>) -> Self {
        Self {
            yaml,
            mr_green: None,
            fixed_today: None,
        }
    }

    pub fn with_mr_green(mut self, loader: Box<dyn StreamLoader>) -> Self {
        self.mr_green = Some(loader);
        self
    }

    /// Pin the skill's "today" (tests only; production uses the local date).
    pub fn with_today(mut self, today: NaiveDate) -> Self {
        self.fixed_today = Some(today);
        self
    }

    pub fn fixed_today(&self) -> Option<NaiveDate> {
        self.fixed_today
    }

    pub fn dates(&self, stream: Stream, today: NaiveDate) -> Result<Vec<NaiveDate>, LoadError> {
        match stream {
            Stream::MrGreen => match self.mr_green.as_deref() {
                Some(loader) => loader.dates(stream, today),
                None => Err(LoadError::YamlMissing),
            },
            _ => self.yaml.dates(stream, today),
        }
    }
}

#[path = "waste_schedule_set.rs"]
mod set;
pub use set::{missing_years_at_boot, EmbeddedYamlLoader, WasteScheduleSet};

#[cfg(test)]
#[path = "waste_schedule_rollover_tests.rs"]
pub(crate) mod rollover_tests;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn schedule() -> WasteSchedule {
        load_for_year(2026).expect("2026 schedule embedded")
    }

    // ── Task 3.1: RED — first failing test for next-karton resolution.
    // spec: waste-collection-schedule/karton-absolute-lookup
    #[test]
    fn next_karton_after_21may_is_2jul() {
        let s = schedule();
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        assert_eq!(
            s.next_date_for(Stream::Karton, today).unwrap(),
            NaiveDate::from_ymd_opt(2026, 7, 2).unwrap()
        );
    }

    // ── Task 3.3: per-stream branches.

    // spec: waste-collection-schedule/kehricht-skips-holiday
    #[test]
    fn kehricht_skips_holiday_karfreitag() {
        let s = schedule();
        // 2026-04-02 is Thursday; next configured day is Friday 04-03,
        // which is Karfreitag and in the `skipped` list. Resolver must
        // jump to the next Tuesday or Friday — 04-07 (Tuesday).
        let today = NaiveDate::from_ymd_opt(2026, 4, 2).unwrap();
        let got = s.next_date_for(Stream::Kehricht, today).unwrap();
        assert_eq!(got, NaiveDate::from_ymd_opt(2026, 4, 7).unwrap());
    }

    #[test]
    fn gruengut_summer_wednesday() {
        let s = schedule();
        // July is in weekly_months; next Wednesday from a Monday should
        // be the same week's Wednesday.
        let today = NaiveDate::from_ymd_opt(2026, 7, 6).unwrap(); // Mon
        let got = s.next_date_for(Stream::Gruengut, today).unwrap();
        assert_eq!(got, NaiveDate::from_ymd_opt(2026, 7, 8).unwrap());
    }

    // spec: waste-collection-schedule/gr-ngut-winter-biweekly
    #[test]
    fn gruengut_winter_biweekly_picks_listed_date() {
        let s = schedule();
        // January 10 — winter month, no weekly rule. Next listed winter
        // date on/after the 10th is the 21st.
        let today = NaiveDate::from_ymd_opt(2026, 1, 10).unwrap();
        let got = s.next_date_for(Stream::Gruengut, today).unwrap();
        assert_eq!(got, NaiveDate::from_ymd_opt(2026, 1, 21).unwrap());
    }

    // spec: waste-collection-schedule/gr-ngut-winter-to-summer-transition
    #[test]
    fn gruengut_winter_to_summer_transition() {
        let s = schedule();
        // Feb 25 — past Feb 18 winter date. March's weekly_months kicks
        // in: first Wednesday of March is 2026-03-04.
        let today = NaiveDate::from_ymd_opt(2026, 2, 25).unwrap();
        let got = s.next_date_for(Stream::Gruengut, today).unwrap();
        assert_eq!(got, NaiveDate::from_ymd_opt(2026, 3, 4).unwrap());
    }

    #[test]
    fn laub_inside_window_returns_grunegut_day() {
        let s = schedule();
        // 2026-10-12 (Mon) — inside the Laub window (07.10–23.12). Next
        // Grüngut day (October is weekly Wednesdays) is 10-14.
        let today = NaiveDate::from_ymd_opt(2026, 10, 12).unwrap();
        let got = s.next_date_for(Stream::Laub, today).unwrap();
        assert_eq!(got, NaiveDate::from_ymd_opt(2026, 10, 14).unwrap());
    }

    #[test]
    fn laub_before_window_jumps_to_window_start() {
        let s = schedule();
        // 2026-09-01 — before the Laub window opens on 10-07. Window
        // start is itself a Wednesday and inside weekly_months, so it
        // counts as a Grüngut day.
        let today = NaiveDate::from_ymd_opt(2026, 9, 1).unwrap();
        let got = s.next_date_for(Stream::Laub, today).unwrap();
        assert_eq!(got, NaiveDate::from_ymd_opt(2026, 10, 7).unwrap());
    }

    #[test]
    fn laub_after_window_returns_freshness_failure() {
        let s = schedule();
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let err = s.next_date_for(Stream::Laub, today).unwrap_err();
        assert_eq!(err.stream, Some(Stream::Laub));
        assert_eq!(
            err.last_covered,
            Some(NaiveDate::from_ymd_opt(2026, 12, 23).unwrap())
        );
    }

    // ── Task 3.4: next_any across streams.

    #[test]
    fn next_any_returns_soonest_across_streams() {
        let s = schedule();
        // 2026-05-20 (Wed) — Grüngut is today (weekly Wednesday in May).
        // That's the soonest. Confirms next_any treats today as eligible.
        let today = NaiveDate::from_ymd_opt(2026, 5, 20).unwrap();
        let (stream, date) = s.next_any(today).unwrap();
        assert_eq!(stream, Stream::Gruengut);
        assert_eq!(date, today);
    }

    #[test]
    fn next_any_picks_kehricht_when_earliest() {
        let s = schedule();
        // 2026-05-19 (Tue) — Kehricht runs Tue/Fri; today is a collection
        // day. Soonest across all streams must be today's Kehricht.
        let today = NaiveDate::from_ymd_opt(2026, 5, 19).unwrap();
        let (stream, date) = s.next_any(today).unwrap();
        assert_eq!(stream, Stream::Kehricht);
        assert_eq!(date, today);
    }

    // ── Task 3.5: freshness-failure cases.

    #[test]
    fn karton_past_end_of_year_fails_with_last_date() {
        let s = schedule();
        let today = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let err = s.next_date_for(Stream::Karton, today).unwrap_err();
        assert_eq!(err.stream, Some(Stream::Karton));
        assert_eq!(
            err.last_covered,
            Some(NaiveDate::from_ymd_opt(2026, 12, 3).unwrap())
        );
    }

    #[test]
    fn next_any_after_year_end_fails() {
        let s = schedule();
        // Past Dec 31 of the schedule's year — every stream exhausted.
        let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
        let err = s.next_any(today).unwrap_err();
        assert!(err.stream.is_none());
        // last_covered is the schedule horizon.
        assert_eq!(
            err.last_covered,
            Some(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap())
        );
    }

    // ── Task 3.6: constraints on the embedded YAML.

    // Every constraint runs against EVERY embedded year, so a new
    // year's file is checked the day it is added.
    fn every_embedded_year() -> Vec<WasteSchedule> {
        WasteScheduleSet::embedded().iter().cloned().collect()
    }

    #[test]
    fn karton_dates_are_all_thursdays_and_count_eight() {
        for s in every_embedded_year() {
            assert_eq!(s.karton.len(), 8, "Karton {}: 8 collections per year", s.year);
            for d in &s.karton {
                assert_eq!(
                    d.weekday(),
                    Weekday::Thu,
                    "Karton date {d} is not a Thursday — check the YAML",
                );
            }
        }
    }

    #[test]
    fn papier_dates_are_all_thursdays_and_count_eight() {
        for s in every_embedded_year() {
            assert_eq!(s.papier.len(), 8, "Papier {}: 8 collections per year", s.year);
            for d in &s.papier {
                assert_eq!(
                    d.weekday(),
                    Weekday::Thu,
                    "Papier date {d} is not a Thursday — check the YAML",
                );
            }
        }
    }

    #[test]
    fn christbaum_three_dates() {
        for s in every_embedded_year() {
            assert_eq!(s.christbaum.len(), 3, "Christbaum {}: 3 dates per year", s.year);
        }
    }

    #[test]
    fn gruengut_winter_dates_are_wednesdays() {
        for s in every_embedded_year() {
            for d in &s.gruengut.winter_dates {
                assert_eq!(
                    d.weekday(),
                    Weekday::Wed,
                    "Grüngut winter date {d} is not a Wednesday",
                );
            }
        }
    }

    #[test]
    fn all_dates_fall_in_the_declared_year() {
        for s in every_embedded_year() {
            let year = s.year;
            let mut all: Vec<NaiveDate> = Vec::new();
            all.extend(&s.karton);
            all.extend(&s.papier);
            all.extend(&s.christbaum);
            all.extend(&s.sonderabfall_kuesnacht);
            all.extend(&s.kehricht.skipped);
            all.extend(&s.gruengut.winter_dates);
            all.push(s.laub.window.start);
            all.push(s.laub.window.end);
            for d in all {
                assert_eq!(d.year(), year, "date {d} is not in declared year {year}");
            }
        }
    }

    #[test]
    fn load_unknown_year_returns_none() {
        assert!(load_for_year(2099).is_none());
    }

    // ── StreamLoader trait + EmbeddedYamlLoader + StreamLoaderRegistry ──

    fn yaml_loader() -> EmbeddedYamlLoader {
        EmbeddedYamlLoader::new(Some(Arc::new(schedule())))
    }

    #[test]
    fn yaml_loader_returns_upcoming_karton_dates() {
        let l = yaml_loader();
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let got = l.dates(Stream::Karton, today).unwrap();
        // 8 Karton dates per year; on 2026-05-23 the first three are
        // already past, so 5 remain.
        assert!(got.iter().all(|d| *d >= today));
        assert_eq!(
            got.first().copied(),
            Some(NaiveDate::from_ymd_opt(2026, 7, 2).unwrap())
        );
    }

    #[test]
    fn yaml_loader_yaml_exhausted_carries_last_date() {
        let l = yaml_loader();
        let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
        let err = l.dates(Stream::Karton, today).unwrap_err();
        match err {
            LoadError::YamlExhausted { stream, last_date } => {
                assert_eq!(stream, Stream::Karton);
                assert_eq!(
                    last_date,
                    Some(NaiveDate::from_ymd_opt(2026, 12, 3).unwrap())
                );
            }
            other => panic!("expected YamlExhausted, got {other:?}"),
        }
    }

    #[test]
    fn yaml_loader_missing_schedule_returns_yaml_missing() {
        let l = EmbeddedYamlLoader::new(None);
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        assert_eq!(l.dates(Stream::Karton, today), Err(LoadError::YamlMissing));
    }

    #[test]
    fn yaml_loader_enumerates_kehricht_skipping_holidays() {
        let l = yaml_loader();
        // 2026-04-02 (Thu) — next configured day is Fri 04-03, but
        // Karfreitag is in `skipped`. The enumerated list MUST omit
        // 2026-04-03 and start at 2026-04-07 (next Tue).
        let today = NaiveDate::from_ymd_opt(2026, 4, 2).unwrap();
        let got = l.dates(Stream::Kehricht, today).unwrap();
        assert!(!got.contains(&NaiveDate::from_ymd_opt(2026, 4, 3).unwrap()));
        assert_eq!(
            got.first().copied(),
            Some(NaiveDate::from_ymd_opt(2026, 4, 7).unwrap())
        );
    }

    #[test]
    fn upcoming_dates_for_mr_green_is_empty_from_yaml() {
        let s = schedule();
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        assert!(s.upcoming_dates_for(Stream::MrGreen, today).is_empty());
    }

    #[test]
    fn registry_dispatches_yaml_for_municipal_streams() {
        let reg = StreamLoaderRegistry::new(Box::new(yaml_loader()));
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        let got = reg.dates(Stream::Karton, today).unwrap();
        assert_eq!(
            got.first().copied(),
            Some(NaiveDate::from_ymd_opt(2026, 7, 2).unwrap())
        );
    }

    #[test]
    fn registry_without_mr_green_returns_yaml_missing_for_mr_green() {
        let reg = StreamLoaderRegistry::new(Box::new(yaml_loader()));
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        assert_eq!(
            reg.dates(Stream::MrGreen, today),
            Err(LoadError::YamlMissing)
        );
    }

    // A trivial stub loader used by registry tests; the real Mr. Green
    // loader lives in `skills::mr_green_loader`.
    struct StubLoader(Result<Vec<NaiveDate>, LoadError>);
    impl StreamLoader for StubLoader {
        fn dates(&self, _stream: Stream, _today: NaiveDate) -> Result<Vec<NaiveDate>, LoadError> {
            self.0.clone()
        }
    }

    #[test]
    fn registry_with_mr_green_dispatches_to_attached_loader() {
        let expected = NaiveDate::from_ymd_opt(2026, 5, 30).unwrap();
        let reg = StreamLoaderRegistry::new(Box::new(yaml_loader()))
            .with_mr_green(Box::new(StubLoader(Ok(vec![expected]))));
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        assert_eq!(reg.dates(Stream::MrGreen, today), Ok(vec![expected]));
        // Municipal still goes through YAML.
        assert!(reg.dates(Stream::Karton, today).is_ok());
    }

    #[test]
    fn registry_propagates_mr_green_network_failure() {
        let reg = StreamLoaderRegistry::new(Box::new(yaml_loader()))
            .with_mr_green(Box::new(StubLoader(Err(LoadError::Network))));
        let today = NaiveDate::from_ymd_opt(2026, 5, 23).unwrap();
        assert_eq!(reg.dates(Stream::MrGreen, today), Err(LoadError::Network));
        // Cardboard still resolves — failure isolation at the registry level.
        assert!(reg.dates(Stream::Karton, today).is_ok());
    }
}
