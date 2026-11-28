//! The Kev play and ask thresholds are orchestrator settings (openspec change
//! `kev-ranker`, task 4.4): read once from the environment when the subsystem
//! config is built at startup, falling back to 0.6 / 0.4 with a warning when
//! the pair is unusable.
//!
//! Own test binary because the test installs a log-capturing subscriber.

use std::io::Write;
use std::sync::{Arc, Mutex};

use radiobox_orchestrator::config::subsystems::SubsystemConfig;
use radiobox_orchestrator::ranker_backend::RankerBackend;
use radiobox_orchestrator::ranker_bands::{Band, RankerBands};

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Build the subsystem config from an environment holding the Kev backend and
/// `bands`; return the bands it carries and the warnings logged while building.
fn bands_from_env(bands: &[(&str, &str)]) -> (RankerBands, String) {
    let mut env: Vec<(String, String)> = vec![
        ("RADIOBOX_RANKER_BACKEND".into(), "kev".into()),
        ("RADIOBOX_KEV_URL".into(), "http://kev.test:8009".into()),
    ];
    env.extend(bands.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let get = move |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());

    let captured = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(captured.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .finish();
    let cfg = tracing::subscriber::with_default(subscriber, || {
        SubsystemConfig::try_from_lookup(&get).expect("a valid ranker config")
    });
    let logs = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    match cfg.ranker {
        RankerBackend::Kev(kev) => (kev.bands, logs),
        other => panic!("expected the Kev backend, got {other:?}"),
    }
}

// spec: content-resolution/the-thresholds-are-settings
#[test]
fn the_bands_use_the_thresholds_set_in_the_environment_and_a_bad_pair_warns_and_falls_back() {
    // Configured: 0.7 / 0.3, and the bands cut there, not at 0.6 / 0.4.
    let (bands, logs) = bands_from_env(&[
        ("RADIOBOX_KEV_PLAY_AT", "0.7"),
        ("RADIOBOX_KEV_ASK_AT", "0.3"),
    ]);
    assert_eq!(
        bands,
        RankerBands {
            play_at: 0.7,
            ask_at: 0.3
        }
    );
    assert_eq!(
        bands.band(0.65),
        Band::Ask,
        "0.65 would play at the default 0.6"
    );
    assert_eq!(bands.band(0.7), Band::Play);
    assert_eq!(
        bands.band(0.35),
        Band::Ask,
        "0.35 would refuse at the default 0.4"
    );
    assert_eq!(bands.band(0.29), Band::Refuse);
    assert!(!logs.contains("WARN"), "a valid pair warns: {logs}");

    // Unusable: either value outside 0 to 1, or ask above play. Both fall back
    // and the orchestrator says so.
    for bad in [
        vec![("RADIOBOX_KEV_PLAY_AT", "1.5")],
        vec![("RADIOBOX_KEV_ASK_AT", "-0.1")],
        vec![
            ("RADIOBOX_KEV_PLAY_AT", "0.3"),
            ("RADIOBOX_KEV_ASK_AT", "0.5"),
        ],
    ] {
        let (bands, logs) = bands_from_env(&bad);
        assert_eq!(
            bands,
            RankerBands {
                play_at: 0.6,
                ask_at: 0.4
            },
            "{bad:?}"
        );
        let warning = logs
            .lines()
            .find(|l| l.contains("WARN") && l.contains("invalid Kev ranker bands"))
            .unwrap_or_else(|| panic!("{bad:?}: no warning in: {logs}"));
        assert!(warning.contains("0.6 / 0.4"), "{warning}");
    }
}
