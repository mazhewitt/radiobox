//! latency-observability: the orchestrator's span line, as it reaches stderr,
//! parses as one JSON object carrying every `radiobox.span/v1` required field
//! with its documented type.
//!
//! libtest captures stderr in-process, so the test re-runs itself as a child
//! process and reads the child's real stderr.

use radiobox_common::span::SpanGuard;
use serde_json::Value;
use std::process::Command;
use uuid::Uuid;

const CHILD_ENV: &str = "RADIOBOX_SPAN_JSON_CHILD";
const TURN_ENV: &str = "RADIOBOX_SPAN_JSON_TURN";
const TEST_NAME: &str = "orchestrator_span_line_parses_as_json_with_every_v1_field_typed";

fn is_uuid_v4(s: &str) -> bool {
    Uuid::parse_str(s).is_ok_and(|u| u.get_version_num() == 4)
        && s.len() == 36
        && s == s.to_lowercase()
}

// spec: latency-observability/span-line-is-parseable-json
#[test]
fn orchestrator_span_line_parses_as_json_with_every_v1_field_typed() {
    if std::env::var_os(CHILD_ENV).is_some() {
        let turn_id: Uuid = std::env::var(TURN_ENV).expect("turn env").parse().expect("uuid");
        SpanGuard::start("orchestrator", "orch.recv", turn_id)
            .attr("intent", "live_radio")
            .attr("hits", 3i64)
            .attr("score", 0.5f64)
            .attr("cached", false)
            .end(true);
        return;
    }

    let turn_id = Uuid::new_v4();
    let out = Command::new(std::env::current_exe().expect("current exe"))
        .args(["--exact", TEST_NAME, "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, "1")
        .env(TURN_ENV, turn_id.to_string())
        .output()
        .expect("spawn child test");
    assert!(out.status.success(), "child failed: {out:?}");
    let stderr = String::from_utf8(out.stderr).expect("utf8 stderr");
    let span_lines: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("\"schema\":\"radiobox.span/v1\""))
        .collect();
    assert_eq!(span_lines.len(), 1, "stderr: {stderr:?}");

    let v: Value = serde_json::from_str(span_lines[0]).expect("span line parses as JSON");
    assert!(v.is_object(), "span line is a JSON object: {v}");

    assert_eq!(v["schema"], "radiobox.span/v1");
    let tid = v["turn_id"].as_str().expect("turn_id is a string");
    assert!(is_uuid_v4(tid), "turn_id is a UUID v4: {tid:?}");
    assert_eq!(tid, turn_id.to_string());
    let component = v["component"].as_str().expect("component is a string");
    assert!(
        ["satellite", "orchestrator", "resolver"].contains(&component),
        "component: {component:?}"
    );
    assert_eq!(component, "orchestrator");
    assert_eq!(v["stage"].as_str().expect("stage is a string"), "orch.recv");
    assert!(v["t_start_unix_ns"].is_u64(), "t_start_unix_ns is an integer: {v}");
    assert!(
        v["t_start_unix_ns"].as_u64().unwrap() > 1_600_000_000_000_000_000,
        "t_start_unix_ns is epoch nanoseconds: {v}"
    );
    assert!(
        v["dur_ms"].is_i64() || v["dur_ms"].is_u64(),
        "dur_ms is an integer: {v}"
    );
    assert!(v["dur_ms"].as_i64().unwrap() >= 0, "dur_ms non-negative: {v}");
    assert_eq!(v["ok"].as_bool(), Some(true), "ok is a boolean: {v}");
    let attrs = v["attrs"].as_object().expect("attrs is an object");
    for (k, val) in attrs {
        assert!(
            val.is_string() || val.is_number() || val.is_boolean(),
            "attrs.{k} is a bounded scalar: {val}"
        );
    }
    assert_eq!(attrs["intent"], "live_radio");
    assert_eq!(attrs["hits"], 3);
    assert_eq!(attrs["score"], 0.5);
    assert_eq!(attrs["cached"], false);
}
