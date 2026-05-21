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

    let line = serde_json::to_string(&span_json).unwrap_or_default();
    tracing::info!(target: "radiobox.span", "{}", line);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tracing::subscriber::with_default;
    use tracing_subscriber::layer::SubscriberExt;

    /// A tracing layer that collects span-target log lines into a shared buffer.
    struct CaptureLayer(Arc<Mutex<Vec<String>>>);

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CaptureLayer {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if event.metadata().target() == "radiobox.span" {
                let mut visitor = MsgVisitor(String::new());
                event.record(&mut visitor);
                self.0.lock().unwrap().push(visitor.0);
            }
        }
    }

    struct MsgVisitor(String);
    impl tracing::field::Visit for MsgVisitor {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            if field.name() == "message" {
                self.0 = value.to_string();
            }
        }
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.0 = format!("{:?}", value);
            }
        }
    }

    fn capture_setup() -> (impl tracing::Subscriber, Arc<Mutex<Vec<String>>>) {
        let buf = Arc::new(Mutex::new(Vec::<String>::new()));
        let layer = CaptureLayer(buf.clone());
        let subscriber = tracing_subscriber::registry().with(layer);
        (subscriber, buf)
    }

    #[test]
    fn span_roundtrip_has_required_fields() {
        let (sub, buf) = capture_setup();
        let turn_id = Uuid::new_v4();
        with_default(sub, || {
            let span =
                SpanGuard::start("orchestrator", "orch.recv", turn_id).attr("intent", "live_radio");
            span.end(true);
        });

        let lines = buf.lock().unwrap();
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
        let (sub, buf) = capture_setup();
        let turn_id = Uuid::new_v4();
        with_default(sub, || {
            SpanGuard::start("resolver", "resolver.tier1", turn_id)
                .attr("outcome", "win")
                .attr("count", 42i64)
                .attr("ratio", 0.95f64)
                .attr("cached", true)
                .end(true);
        });

        let lines = buf.lock().unwrap();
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
        let (sub, buf) = capture_setup();
        let turn_id = Uuid::new_v4();
        with_default(sub, || {
            let _guard = SpanGuard::start("satellite", "wake.capture", turn_id);
            // drop without calling .end()
        });

        let lines = buf.lock().unwrap();
        assert_eq!(lines.len(), 1, "Drop must emit a span line");
        let v: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(v["schema"], "radiobox.span/v1");
        assert_eq!(v["ok"], false, "Drop-emitted span must have ok=false");
    }

    #[test]
    fn end_does_not_double_emit() {
        let (sub, buf) = capture_setup();
        let turn_id = Uuid::new_v4();
        with_default(sub, || {
            SpanGuard::start("orchestrator", "voice.intent", turn_id).end(true);
        });

        let lines = buf.lock().unwrap();
        assert_eq!(lines.len(), 1, "end() must emit exactly one span, not two");
    }
}
