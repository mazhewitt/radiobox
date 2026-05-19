//! Integration test asserting that `build_llm_aggregate()` does not emit a
//! `SpotifyClient degraded` WARN on construction.
//!
//! Spec: spotify-playback § "Aggregator-init stub SpotifyClient does not emit
//! degraded warnings" — the stub client supplied to the aggregator is never
//! dispatched against and its permanently-degraded state is by design, not a
//! signal. The WARN must be suppressed so boot logs only show degraded warnings
//! for the real token.

use std::sync::{Arc, Mutex};
use tracing::Level;
use tracing::subscriber::with_default;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;

use radiobox_orchestrator::skills::build_llm_aggregate;

#[derive(Default)]
struct CaptureLayer {
    events: Arc<Mutex<Vec<(Level, String, &'static str)>>>,
}

impl<S: tracing::Subscriber> Layer<S> for CaptureLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        struct V(String);
        impl tracing::field::Visit for V {
            fn record_debug(
                &mut self,
                _f: &tracing::field::Field,
                v: &dyn std::fmt::Debug,
            ) {
                use std::fmt::Write;
                let _ = write!(&mut self.0, "{:?} ", v);
            }
        }
        let mut v = V(String::new());
        event.record(&mut v);
        self.events.lock().unwrap().push((
            *event.metadata().level(),
            v.0,
            event.metadata().target(),
        ));
    }
}

#[test]
fn build_llm_aggregate_emits_no_spotify_degraded_warn() {
    let captured: Arc<Mutex<Vec<(Level, String, &'static str)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let layer = CaptureLayer {
        events: Arc::clone(&captured),
    };
    let subscriber = tracing_subscriber::registry().with(layer);

    with_default(subscriber, || {
        let _ = build_llm_aggregate();
    });

    let events = captured.lock().unwrap();
    let spotify_warns: Vec<_> = events
        .iter()
        .filter(|(l, msg, target)| {
            *l == Level::WARN
                && (*target == "spotify" || msg.contains("SpotifyClient degraded"))
        })
        .collect();

    assert!(
        spotify_warns.is_empty(),
        "build_llm_aggregate() must not emit SpotifyClient degraded WARN; got: {:?}",
        spotify_warns
    );
}
