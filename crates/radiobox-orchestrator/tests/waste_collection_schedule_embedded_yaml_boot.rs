//! Boot-time loading of the embedded municipal waste-collection YAML:
//! the current-year file loads and answers municipal queries through the
//! same loader registry `server.rs` builds, and a malformed file fails
//! loud instead of becoming an empty schedule.

use std::sync::Arc;

use chrono::NaiveDate;
use radiobox_orchestrator::waste_schedule::{
    load_for_year, parse_embedded_schedule, EmbeddedYamlLoader, Stream, StreamLoaderRegistry,
};

const MUNICIPAL: [Stream; 6] = [
    Stream::Karton,
    Stream::Papier,
    Stream::Kehricht,
    Stream::Gruengut,
    Stream::Christbaum,
    Stream::Laub,
];

// spec: waste-collection-schedule/current-year-yaml-present
#[test]
fn current_year_2026_yaml_loads_and_municipal_streams_answer_queries() {
    let schedule = load_for_year(2026).expect("kuesnacht_2026.yaml is embedded");
    // Wired exactly as server.rs does at startup.
    let registry = StreamLoaderRegistry::new(Box::new(EmbeddedYamlLoader::new(Some(Arc::new(
        schedule,
    )))));
    let today = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    for stream in MUNICIPAL {
        let dates = registry
            .dates(stream, today)
            .unwrap_or_else(|e| panic!("{stream:?} not available: {e:?}"));
        assert!(!dates.is_empty(), "{stream:?} has no dates");
        assert!(
            dates.iter().all(|d| *d >= today && d.format("%Y").to_string() == "2026"),
            "{stream:?} dates outside 2026: {dates:?}"
        );
    }
}

// spec: waste-collection-schedule/malformed-yaml
#[test]
#[should_panic(expected = "embedded waste schedule YAML failed to parse")]
fn malformed_embedded_yaml_fails_loud_at_startup() {
    // Truncated / wrong-shaped document: must panic, never yield an
    // empty schedule.
    let _ = parse_embedded_schedule("municipality: kuesnacht\nyear: 2026\nkarton: [not-a-date\n", 2026);
}

// spec: waste-collection-schedule/malformed-yaml
#[test]
#[should_panic(expected = "embedded waste schedule YAML failed to parse")]
fn empty_embedded_yaml_is_not_treated_as_empty_schedule() {
    let _ = parse_embedded_schedule("", 2026);
}
