//! latency-observability: the Rust span's `dur_ms` comes from `Instant`.
//!
//! A child module of `span` so the guard can be built with a recorded
//! wall-clock start that disagrees with its monotonic start, as if the wall
//! clock had jumped during the stage. `dur_ms` must follow the monotonic
//! start and ignore the wall-clock one.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use uuid::Uuid;

use super::{test_capture_start, test_capture_take, SpanGuard};

const STAGE_MS: u64 = 2_500;
const HOUR_NS: u64 = 3_600 * 1_000_000_000;

// spec: latency-observability/dur-ms-uses-monotonic-clock
#[test]
fn span_dur_ms_follows_instant_not_wall_clock_subtraction() {
    let now_wall_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("wall clock after epoch")
        .as_nanos() as u64;
    // Wall-clock start an hour in the past (clock jumped forward during the
    // stage) and an hour in the future (clock jumped backwards).
    for t_start_unix_ns in [now_wall_ns - HOUR_NS, now_wall_ns + HOUR_NS] {
        let outer = Instant::now();
        let monotonic_start = outer
            .checked_sub(Duration::from_millis(STAGE_MS))
            .expect("monotonic clock older than the stage");

        test_capture_start();
        SpanGuard {
            component: "orchestrator",
            stage: "orch.recv",
            turn_id: Uuid::new_v4(),
            t_start_unix_ns,
            monotonic_start,
            attrs: HashMap::new(),
            ended: false,
        }
        .end(true);
        let upper_ms = STAGE_MS as i64 + outer.elapsed().as_millis() as i64;

        let lines = test_capture_take();
        assert_eq!(lines.len(), 1, "expected exactly one span line: {lines:?}");
        let v: Value = serde_json::from_str(&lines[0]).expect("span line is JSON");
        let dur_ms = v["dur_ms"].as_i64().expect("dur_ms is an integer");
        assert!(
            (STAGE_MS as i64..=upper_ms).contains(&dur_ms),
            "dur_ms {dur_ms} must be the monotonic elapsed time \
             ({STAGE_MS}..={upper_ms} ms), not wall-clock subtraction \
             (wall start {t_start_unix_ns}, now {now_wall_ns})"
        );
        assert_eq!(v["t_start_unix_ns"].as_u64(), Some(t_start_unix_ns));
    }
}
