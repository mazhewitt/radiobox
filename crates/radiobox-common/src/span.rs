use std::collections::HashMap;
use std::future::Future;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use uuid::Uuid;

tokio::task_local! {
    static CURRENT_TURN_ID: Uuid;
}

/// Run `f` with the given `turn_id` available via [`current_turn_id`].
pub async fn run_with_turn_id<F, O>(turn_id: Uuid, f: F) -> O
where
    F: Future<Output = O>,
{
    CURRENT_TURN_ID.scope(turn_id, f).await
}

/// Return the turn ID set by the nearest enclosing [`run_with_turn_id`], or `None`.
pub fn current_turn_id() -> Option<Uuid> {
    CURRENT_TURN_ID.try_with(|id| *id).ok()
}

/// A bounded scalar value allowed in span `attrs`.
#[derive(Debug, Clone)]
pub enum AttrValue {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl From<&str> for AttrValue {
    fn from(s: &str) -> Self {
        AttrValue::Str(s.to_string())
    }
}
impl From<String> for AttrValue {
    fn from(s: String) -> Self {
        AttrValue::Str(s)
    }
}
impl From<i64> for AttrValue {
    fn from(n: i64) -> Self {
        AttrValue::Int(n)
    }
}
impl From<u64> for AttrValue {
    fn from(n: u64) -> Self {
        AttrValue::Int(n as i64)
    }
}
impl From<i32> for AttrValue {
    fn from(n: i32) -> Self {
        AttrValue::Int(n as i64)
    }
}
impl From<u32> for AttrValue {
    fn from(n: u32) -> Self {
        AttrValue::Int(n as i64)
    }
}
impl From<f64> for AttrValue {
    fn from(f: f64) -> Self {
        AttrValue::Float(f)
    }
}
impl From<bool> for AttrValue {
    fn from(b: bool) -> Self {
        AttrValue::Bool(b)
    }
}

impl From<AttrValue> for Value {
    fn from(a: AttrValue) -> Value {
        match a {
            AttrValue::Str(s) => Value::String(s),
            AttrValue::Int(n) => json!(n),
            AttrValue::Float(f) => json!(f),
            AttrValue::Bool(b) => Value::Bool(b),
        }
    }
}

/// A timing guard for one named stage in the `radiobox.span/v1` schema.
///
/// Drop emits the span with `ok=false` if [`SpanGuard::end`] was not called.
pub struct SpanGuard {
    component: &'static str,
    stage: &'static str,
    turn_id: Uuid,
    t_start_unix_ns: u64,
    monotonic_start: Instant,
    attrs: HashMap<String, AttrValue>,
    ended: bool,
}

impl SpanGuard {
    /// Start a span for `stage` on `component`, tagged with `turn_id`.
    pub fn start(component: &'static str, stage: &'static str, turn_id: Uuid) -> Self {
        let t_start_unix_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        Self {
            component,
            stage,
            turn_id,
            t_start_unix_ns,
            monotonic_start: Instant::now(),
            attrs: HashMap::new(),
            ended: false,
        }
    }

    /// Attach a scalar attribute to the span (builder-style).
    pub fn attr(mut self, key: impl Into<String>, value: impl Into<AttrValue>) -> Self {
        self.attrs.insert(key.into(), value.into());
        self
    }

    /// Set an attribute in-place (for spans built with `let mut`).
    pub fn set_attr(&mut self, key: impl Into<String>, value: impl Into<AttrValue>) {
        self.attrs.insert(key.into(), value.into());
    }

    /// Close the span with the given success flag and emit the JSON line.
    pub fn end(mut self, ok: bool) {
        self.ended = true;
        emit_span(
            self.component,
            self.stage,
            self.turn_id,
            self.t_start_unix_ns,
            self.monotonic_start,
            ok,
            &self.attrs,
        );
    }
}

impl Drop for SpanGuard {
    fn drop(&mut self) {
        if !self.ended {
            emit_span(
                self.component,
                self.stage,
                self.turn_id,
                self.t_start_unix_ns,
                self.monotonic_start,
                false,
                &self.attrs,
            );
        }
    }
}

/// Build the bare JSON line for a span.
///
/// This is the only emission path — callers get back a `String` and decide
/// where it goes (production: `eprintln!` to stderr; tests: intercepted).
fn span_line(
    component: &'static str,
    stage: &'static str,
    turn_id: Uuid,
    t_start_unix_ns: u64,
    dur_ms: i64,
    ok: bool,
    attrs: &HashMap<String, AttrValue>,
) -> String {
    let ts = chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.9fZ")
        .to_string();
    let attrs_map: Map<String, Value> = attrs
        .iter()
        .map(|(k, v)| (k.clone(), Value::from(v.clone())))
        .collect();

    let span_json = json!({
        "ts": ts,
        "schema": "radiobox.span/v1",
        "turn_id": turn_id.to_string(),
        "component": component,
        "stage": stage,
        "t_start_unix_ns": t_start_unix_ns,
        "dur_ms": dur_ms,
        "ok": ok,
        "attrs": attrs_map,
    });

    serde_json::to_string(&span_json).unwrap_or_default()
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static TEST_SINK: std::cell::RefCell<Option<Vec<String>>> =
        const { std::cell::RefCell::new(None) };
}

/// Test-only hook: start intercepting emitted span lines on the current
/// thread instead of writing them to stderr. Only compiled for unit tests
/// (`cfg(test)`) or crates that opt in via the `test-support` feature
/// (e.g. integration tests in dependent crates) — production builds never
/// see this.
#[cfg(any(test, feature = "test-support"))]
pub fn test_capture_start() {
    TEST_SINK.with(|s| *s.borrow_mut() = Some(Vec::new()));
}

/// Test-only hook: stop intercepting and return the lines captured since
/// the last [`test_capture_start`].
#[cfg(any(test, feature = "test-support"))]
pub fn test_capture_take() -> Vec<String> {
    TEST_SINK.with(|s| s.borrow_mut().take().unwrap_or_default())
}

fn emit_span(
    component: &'static str,
    stage: &'static str,
    turn_id: Uuid,
    t_start_unix_ns: u64,
    monotonic_start: Instant,
    ok: bool,
    attrs: &HashMap<String, AttrValue>,
) {
    let dur_ms = monotonic_start.elapsed().as_millis() as i64;
    let line = span_line(
        component,
        stage,
        turn_id,
        t_start_unix_ns,
        dur_ms,
        ok,
        attrs,
    );
    #[cfg(any(test, feature = "test-support"))]
    {
        let captured = TEST_SINK.with(|s| {
            let mut sink = s.borrow_mut();
            if let Some(vec) = sink.as_mut() {
                vec.push(line.clone());
                true
            } else {
                false
            }
        });
        if captured {
            return;
        }
    }
    eprintln!("{line}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn span_roundtrip_has_required_fields() {
        let turn_id = Uuid::new_v4();
        test_capture_start();
        SpanGuard::start("orchestrator", "orch.recv", turn_id)
            .attr("intent", "live_radio")
            .end(true);

        let lines = test_capture_take();
        assert_eq!(lines.len(), 1, "expected exactly one span line");
        let v: Value = serde_json::from_str(&lines[0]).expect("span line must be valid JSON");

        assert_eq!(v["schema"], "radiobox.span/v1");
        assert_eq!(v["component"], "orchestrator");
        assert_eq!(v["stage"], "orch.recv");
        assert_eq!(v["turn_id"], turn_id.to_string());
        assert_eq!(v["ok"], true);
        assert!(
            v["dur_ms"].as_i64().unwrap_or(-1) >= 0,
            "dur_ms must be non-negative"
        );
        assert!(
            v["t_start_unix_ns"].as_u64().is_some(),
            "t_start_unix_ns must be present"
        );
        assert!(v["attrs"].is_object(), "attrs must be an object");
        assert_eq!(v["attrs"]["intent"], "live_radio");
    }

    #[test]
    fn span_attrs_are_flat_scalars() {
        let turn_id = Uuid::new_v4();
        test_capture_start();
        SpanGuard::start("resolver", "resolver.tier1", turn_id)
            .attr("outcome", "win")
            .attr("count", 42i64)
            .attr("ratio", 0.95f64)
            .attr("cached", true)
            .end(true);

        let lines = test_capture_take();
        let v: Value = serde_json::from_str(&lines[0]).unwrap();
        let attrs = v["attrs"].as_object().unwrap();
        for val in attrs.values() {
            assert!(
                val.is_string() || val.is_number() || val.is_boolean(),
                "attr value must be a bounded scalar, got: {val}"
            );
        }
    }

    #[test]
    fn drop_emits_span_when_end_not_called() {
        let turn_id = Uuid::new_v4();
        test_capture_start();
        {
            let _guard = SpanGuard::start("satellite", "wake.capture", turn_id);
            // drop without calling .end()
        }

        let lines = test_capture_take();
        assert_eq!(lines.len(), 1, "Drop must emit a span line");
        let v: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(v["schema"], "radiobox.span/v1");
        assert_eq!(v["ok"], false, "Drop-emitted span must have ok=false");
    }

    #[test]
    fn end_does_not_double_emit() {
        let turn_id = Uuid::new_v4();
        test_capture_start();
        SpanGuard::start("orchestrator", "voice.intent", turn_id).end(true);

        let lines = test_capture_take();
        assert_eq!(lines.len(), 1, "end() must emit exactly one span, not two");
    }

    #[test]
    fn span_line_is_bare_json_no_tracing_prefix() {
        let turn_id = Uuid::new_v4();
        let mut attrs: HashMap<String, AttrValue> = HashMap::new();
        attrs.insert("intent".to_string(), AttrValue::from("live_radio"));

        let line = span_line(
            "orchestrator",
            "orch.recv",
            turn_id,
            12345u64,
            7i64,
            true,
            &attrs,
        );

        // Must be bare JSON — no tracing prefix or wrapping
        assert!(
            line.starts_with('{'),
            "span_line must return bare JSON starting with '{{', got: {line:?}"
        );

        // Compact JSON: no spaces around colons (serde_json::to_string default)
        assert!(
            line.contains(r#""schema":"radiobox.span/v1""#),
            "must contain compact schema field, got: {line:?}"
        );

        // Round-trip parse: key fields must survive serde round-trip
        let v: Value = serde_json::from_str(&line).expect("span_line output must be valid JSON");
        assert_eq!(v["component"], "orchestrator");
        assert_eq!(v["stage"], "orch.recv");
        assert_eq!(v["turn_id"], turn_id.to_string());
        assert_eq!(v["ok"], true);
        assert_eq!(v["dur_ms"], 7);
        assert_eq!(v["t_start_unix_ns"], 12345);
        assert_eq!(v["attrs"]["intent"], "live_radio");
    }
}
