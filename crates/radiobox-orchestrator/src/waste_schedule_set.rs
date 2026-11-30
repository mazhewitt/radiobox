//! Every embedded year's calendar, and the municipal `StreamLoader` that
//! picks the year from each question's `today` and continues into the
//! next embedded year when the current one has no date left.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{Datelike, NaiveDate};

use super::{load_for_year, LoadError, Stream, StreamLoader, WasteSchedule, EMBEDDED};

/// Every embedded year's schedule, keyed by year. The loader picks the
/// year from each question's `today` rather than once at boot.
#[derive(Debug, Clone, Default)]
pub struct WasteScheduleSet {
    years: BTreeMap<i32, Arc<WasteSchedule>>,
}

impl WasteScheduleSet {
    /// Parse every embedded YAML (panics on a malformed one, as before).
    pub fn embedded() -> Self {
        Self::from_schedules(EMBEDDED.iter().filter_map(|(y, _)| load_for_year(*y)).map(Arc::new))
    }

    pub fn from_schedules(schedules: impl IntoIterator<Item = Arc<WasteSchedule>>) -> Self {
        Self { years: schedules.into_iter().map(|s| (s.year, s)).collect() }
    }

    pub fn get(&self, year: i32) -> Option<&WasteSchedule> {
        self.years.get(&year).map(Arc::as_ref)
    }

    pub fn iter(&self) -> impl Iterator<Item = &WasteSchedule> {
        self.years.values().map(Arc::as_ref)
    }
}

/// Years whose missing calendar deserves a boot warning: the current
/// year, and next year in November/December (when the new PDF is out).
pub fn missing_years_at_boot(set: &WasteScheduleSet, today: NaiveDate) -> Vec<i32> {
    let mut missing = Vec::new();
    if set.get(today.year()).is_none() {
        missing.push(today.year());
    }
    if today.month() >= 11 && set.get(today.year() + 1).is_none() {
        missing.push(today.year() + 1);
    }
    missing
}

/// `StreamLoader` for the embedded YAML calendars. Answers from the
/// latest year at or before `today`'s, continued into the following year
/// when embedded. When `today`'s year has no file, last year's file still
/// answers (so the reply names its last date and "needs updating for
/// <today's year>"); with no file for today's year or the one before →
/// `LoadError::YamlMissing` ("I don't have a waste calendar for <year>").
pub struct EmbeddedYamlLoader {
    schedules: WasteScheduleSet,
}

impl EmbeddedYamlLoader {
    /// Single-schedule loader (tests and fixtures).
    pub fn new(schedule: Option<Arc<WasteSchedule>>) -> Self {
        Self::from_set(WasteScheduleSet::from_schedules(schedule))
    }

    pub fn from_set(schedules: WasteScheduleSet) -> Self {
        Self { schedules }
    }

    /// The loader `server.rs` builds: every embedded year.
    pub fn at_boot(today: NaiveDate) -> Self {
        Self::booted(WasteScheduleSet::embedded(), today)
    }

    /// Build from `schedules` at boot time `today`, logging a warning per
    /// year [`missing_years_at_boot`] names. `today` is NOT kept: each
    /// question chooses its own year.
    pub fn booted(schedules: WasteScheduleSet, today: NaiveDate) -> Self {
        for year in missing_years_at_boot(&schedules, today) {
            tracing::warn!(
                year,
                "no waste-collection schedule embedded for {year} — \
                 commit `crates/radiobox-orchestrator/data/waste/kuesnacht_{year}.yaml` \
                 (see docs/agents/waste-calendar-refresh.md)"
            );
        }
        Self::from_set(schedules)
    }
}

impl StreamLoader for EmbeddedYamlLoader {
    fn dates(&self, stream: Stream, today: NaiveDate) -> Result<Vec<NaiveDate>, LoadError> {
        let schedule = self
            .schedules
            .iter()
            .filter(|s| s.year <= today.year() && s.year >= today.year() - 1)
            .last()
            .ok_or(LoadError::YamlMissing)?;
        let mut dates = schedule.upcoming_dates_for(stream, today);
        if let Some(next) = self.schedules.get(schedule.year + 1) {
            let new_year = NaiveDate::from_ymd_opt(next.year, 1, 1).expect("Jan 1 always exists");
            dates.extend(next.upcoming_dates_for(stream, today.max(new_year)));
        }
        if dates.is_empty() {
            return Err(LoadError::YamlExhausted {
                stream,
                last_date: schedule.horizon_for(stream),
            });
        }
        Ok(dates)
    }
}
