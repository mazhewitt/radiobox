//! latency-observability: the raw line a Rust span lands on is the bare JSON
//! object — it begins with `{` and carries no timestamp/level/target prefix
//! or ANSI escape codes.
//!
//! The in-crate tests read `span_line`'s return value; this one reads what
//! actually reaches the process's stderr. It re-runs itself as a child
//! process (libtest captures stderr in-process) with a tracing subscriber
//! installed, so a span routed through `tracing` would show its prefix.

use radiobox_common::span::SpanGuard;
use std::process::Command;
use uuid::Uuid;

const CHILD_ENV: &str = "RADIOBOX_SPAN_LINE_CHILD";
const TEST_NAME: &str = "span_raw_stderr_line_is_bare_json_without_prefix_or_ansi";

// spec: latency-observability/span-line-starts-with-the-json-object-unprefixed
#[test]
fn span_raw_stderr_line_is_bare_json_without_prefix_or_ansi() {
    if std::env::var_os(CHILD_ENV).is_some() {
        // A colourised, prefixed subscriber: if the span went through tracing
        // it would carry a timestamp, level, target and ANSI codes.
        let _ = tracing_subscriber::fmt()
            .with_ansi(true)
            .with_writer(std::io::stderr)
            .try_init();
        tracing::info!("ordinary log line");
        SpanGuard::start("orchestrator", "orch.recv", Uuid::new_v4())
            .attr("intent", "live_radio")
            .end(true);
        return;
    }

    let out = Command::new(std::env::current_exe().expect("current exe"))
        .args(["--exact", TEST_NAME, "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, "1")
        .output()
        .expect("spawn child test");
    assert!(out.status.success(), "child failed: {out:?}");
    let stderr = String::from_utf8(out.stderr).expect("utf8 stderr");
    let span_lines: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("radiobox.span/v1"))
        .collect();
    assert_eq!(span_lines.len(), 1, "stderr: {stderr:?}");
    let line = span_lines[0];
    assert!(line.starts_with('{'), "line must begin with '{{': {line:?}");
    assert!(line.ends_with('}'), "line must end with '}}': {line:?}");
    assert!(!line.contains('\u{1b}'), "no ANSI escapes: {line:?}");
    let v: serde_json::Value = serde_json::from_str(line).expect("bare JSON");
    assert_eq!(v["schema"], "radiobox.span/v1");
    assert_eq!(v["stage"], "orch.recv");
    // The control: the ordinary tracing line in the same stream IS prefixed,
    // so the subscriber was live and the span bypassed it.
    assert!(
        stderr.lines().any(|l| l.contains("ordinary log line") && !l.starts_with('{')),
        "stderr: {stderr:?}"
    );
}
