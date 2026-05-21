//! BBC schedule cache. 30-second TTL per (station_pid, date) entry.
//!
//! Burst restart requests within the same programme should not re-hit Tier 2.
//! The cache is keyed by the date the orchestrator asked for (always "today"
//! in UTC for the live-restart use case), so the longest possible cache hit
//! window is bounded by the TTL, not the programme duration.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::NaiveDate;

use crate::resolve::Schedule;

const TTL: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
pub struct ScheduleCache {
    entries: HashMap<(String, NaiveDate), CachedEntry>,
}

#[derive(Debug, Clone)]
struct CachedEntry {
    schedule: Schedule,
    inserted_at: Instant,
}

impl ScheduleCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    /// Look up an entry. Returns `None` if absent or expired.
    pub fn get(&self, station_pid: &str, date: NaiveDate) -> Option<Schedule> {
        let entry = self.entries.get(&(station_pid.to_string(), date))?;
        if entry.inserted_at.elapsed() > TTL {
            return None;
        }
        Some(entry.schedule.clone())
    }

    /// Insert or replace an entry.
    pub fn insert(&mut self, station_pid: String, date: NaiveDate, schedule: Schedule) {
        self.entries.insert(
            (station_pid, date),
            CachedEntry {
                schedule,
                inserted_at: Instant::now(),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolve::Programme;
    use chrono::{TimeZone, Utc};

    fn fixture_schedule() -> Schedule {
        Schedule {
            programmes: vec![Programme {
                pid: "m1".to_string(),
                title: "PM".to_string(),
                start_time: Utc.with_ymd_and_hms(2026, 5, 16, 17, 0, 0).unwrap(),
                end_time: Utc.with_ymd_and_hms(2026, 5, 16, 18, 0, 0).unwrap(),
            }],
        }
    }

    #[test]
    fn returns_none_when_empty() {
        let cache = ScheduleCache::new();
        let date = NaiveDate::from_ymd_opt(2026, 5, 16).unwrap();
        assert!(cache.get("bbc_radio_fourfm", date).is_none());
    }

    #[test]
    fn returns_value_after_insert() {
        let mut cache = ScheduleCache::new();
        let date = NaiveDate::from_ymd_opt(2026, 5, 16).unwrap();
        cache.insert("bbc_radio_fourfm".to_string(), date, fixture_schedule());
        let hit = cache.get("bbc_radio_fourfm", date).expect("should hit");
        assert_eq!(hit.programmes[0].pid, "m1");
    }

    #[test]
    fn different_station_misses() {
        let mut cache = ScheduleCache::new();
        let date = NaiveDate::from_ymd_opt(2026, 5, 16).unwrap();
        cache.insert("bbc_radio_fourfm".to_string(), date, fixture_schedule());
        assert!(cache.get("bbc_radio_two", date).is_none());
    }
}
