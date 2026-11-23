//! light-control: the orchestrator boots when the Hue Bridge is unreachable.
//! With a groups cache it boots on the cached UUIDs and warns; with no cache
//! it boots Hue-disabled, warns naming the bridge and the pairing tool, binds
//! its HTTP listener, and the periodic re-discovery activates the registered
//! Hue zone once the bridge comes back — no restart.
//!
//! Every test drives the production startup path (`run_server` and/or
//! `init_lights_runtime`, which `run_server` calls) and reaches a fake bridge
//! through `HTTPS_PROXY`, which the production Hue client honours.
//!
//! Own binary on purpose: it installs a process-wide tracing subscriber to
//! capture warnings and mutates process-wide env (`HTTPS_PROXY`,
//! `OLLAMA_BASE_URL`); the tests serialise on [`env_lock`].

mod hue_bridge_common;

use std::io::Write;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use hue_bridge_common::{spawn_fake_bridge, FakeBridge, BALCONY_GROUPED_LIGHT_ID};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::skills::control_lights::hue::GroupEntry;
use radiobox_orchestrator::skills::control_lights::init::init_lights_runtime;
use radiobox_orchestrator::skills::control_lights::{HueGroupsCache, LightCommand, ZoneOutcome};

/// The bridge address in the app_key file. Every https request to it goes
/// through the fake bridge's proxy (see [`route_https_to`]).
const BRIDGE_IP: &str = "127.0.0.1";

/// Longer than the production re-discovery interval (60 s).
const PAST_REDISCOVERY_INTERVAL: Duration = Duration::from_secs(61);

#[derive(Clone)]
struct LogBuf(Arc<Mutex<Vec<u8>>>);

impl Write for LogBuf {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn captured_logs() -> &'static Arc<Mutex<Vec<u8>>> {
    static LOGS: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();
    LOGS.get_or_init(|| {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let writer = LogBuf(buf.clone());
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .init();
        buf
    })
}

/// WARN lines mentioning `needle` (a per-test temp path keeps tests apart).
fn warn_lines_with(needle: &str) -> Vec<String> {
    String::from_utf8_lossy(&captured_logs().lock().unwrap())
        .lines()
        .filter(|l| l.contains("WARN") && l.contains(needle))
        .map(str::to_string)
        .collect()
}

/// Serialises the tests: they share process-wide env and the log buffer.
fn env_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Point every reqwest client built from here on at `bridge`'s proxy.
fn route_https_to(bridge: &FakeBridge) {
    for key in ["NO_PROXY", "no_proxy", "ALL_PROXY", "all_proxy"] {
        std::env::remove_var(key);
    }
    std::env::set_var("HTTPS_PROXY", &bridge.proxy_url);
    std::env::set_var("https_proxy", &bridge.proxy_url);
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind probe listener");
    let port = listener.local_addr().expect("probe listener addr").port();
    drop(listener);
    port
}

/// A config with one Hue zone (balcony) on the bridge at [`BRIDGE_IP`].
fn hue_boot_config(dir: &Path) -> Config {
    let lights = dir.join("lights.yaml");
    std::fs::write(
        &lights,
        "zones:\n- name: balcony\n  aliases: [outside]\n  backend: hue\n  hue_name: balcony\n",
    )
    .unwrap();
    let app_key = dir.join("hue-app-key.json");
    std::fs::write(
        &app_key,
        format!(r#"{{"app_key":"valid-key","bridge_ip":"{BRIDGE_IP}"}}"#),
    )
    .unwrap();
    let mut cfg = Config::test_default();
    cfg.satellite_url = "http://127.0.0.1:1".to_string();
    cfg.asr_url = "http://127.0.0.1:1".to_string();
    cfg.subsystems.ranker_probe_initial_delay = Duration::from_secs(600);
    cfg.subsystems.ranker_probe_interval = Duration::from_secs(600);
    cfg.lights_config_path = lights;
    cfg.hue_app_key_path = app_key;
    cfg.hue_groups_cache_path = dir.join("hue-groups.json");
    cfg.timer_state_path = dir.join("timers.json");
    cfg.http_listen = format!("127.0.0.1:{}", free_port());
    cfg
}

/// Boot the real `run_server` and wait until its HTTP listener accepts.
async fn boot_and_wait_for_listener(cfg: Config) -> tokio::task::JoinHandle<anyhow::Result<()>> {
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
    let addr = cfg.http_listen.clone();
    let server = tokio::spawn(radiobox_orchestrator::server::run_server(cfg));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if tokio::net::TcpStream::connect(&addr).await.is_ok() {
            return server;
        }
        if server.is_finished() {
            panic!("run_server exited instead of binding: {:?}", server.await);
        }
        assert!(Instant::now() < deadline, "HTTP listener never bound on {addr}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

// spec: light-control/bridge-unreachable-at-startup-cache-present
#[tokio::test(flavor = "multi_thread")]
async fn unreachable_bridge_with_cache_boots_on_cached_uuids_and_warns() {
    let _env = env_lock();
    captured_logs();
    let bridge = spawn_fake_bridge(false).await;
    route_https_to(&bridge);
    let dir = tempfile::tempdir().unwrap();
    let cfg = hue_boot_config(dir.path());
    let cache_path = cfg.hue_groups_cache_path.clone();
    let mut cached = HueGroupsCache::default();
    cached.groups.insert(
        "balcony".into(),
        GroupEntry {
            grouped_light_id: "cached-balcony-uuid".into(),
            kind: "room".into(),
        },
    );
    cached.save(&cache_path).unwrap();

    // The orchestrator starts successfully …
    let server = boot_and_wait_for_listener(cfg.clone()).await;
    server.abort();
    assert!(
        bridge.refused.load(Ordering::SeqCst) > 0,
        "startup tried the bridge and found it unreachable"
    );

    // … and logs a warning that it is running on the cache.
    let cache_str = cache_path.display().to_string();
    let warns = warn_lines_with(&cache_str);
    assert!(
        warns.iter().any(|l| l.contains("using cached group map")),
        "expected a cache-fallback warning; got {warns:?}"
    );

    // The zone startup registers drives the cached UUID: once the bridge
    // accepts requests again, Off goes to the cached grouped_light.
    let rt = init_lights_runtime(&cfg)
        .await
        .expect("unreachable bridge with a cache is not fatal")
        .expect("lights runtime registered");
    let zone = rt.find_by_canonical("balcony").expect("balcony zone registered");
    bridge.up.store(true, Ordering::SeqCst);
    match zone.backend.set(LightCommand::Off).await {
        ZoneOutcome::Ok { partial_failures } => assert!(partial_failures.is_empty()),
        other => panic!("expected the cached zone to work, got {other:?}"),
    }
    let puts: Vec<_> = bridge
        .requests()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(puts.len(), 1, "{puts:?}");
    assert_eq!(
        puts[0].path,
        "/clip/v2/resource/grouped_light/cached-balcony-uuid"
    );
}

// spec: light-control/bridge-unreachable-at-startup-no-cache
#[tokio::test(flavor = "multi_thread")]
async fn unreachable_bridge_without_cache_boots_hue_disabled_warns_and_binds() {
    let _env = env_lock();
    captured_logs();
    let bridge = spawn_fake_bridge(false).await;
    route_https_to(&bridge);
    let dir = tempfile::tempdir().unwrap();
    let cfg = hue_boot_config(dir.path());
    let cache_path = cfg.hue_groups_cache_path.clone();
    assert!(!cache_path.exists());

    let server = boot_and_wait_for_listener(cfg).await;
    server.abort();
    assert!(
        bridge.refused.load(Ordering::SeqCst) > 0,
        "startup tried the bridge and found it unreachable"
    );

    let warns = warn_lines_with(&cache_path.display().to_string());
    let boot_warn = warns
        .iter()
        .find(|l| l.contains("Hue zones registered but inactive"))
        .unwrap_or_else(|| panic!("expected a Hue-disabled boot warning; got {warns:?}"));
    assert!(
        boot_warn.contains(&format!("bridge={BRIDGE_IP}")),
        "warning names the bridge: {boot_warn}"
    );
    assert!(
        boot_warn.contains("make pair-hue"),
        "warning points at the pairing tool: {boot_warn}"
    );
}

/// Let the production re-discovery schedule fire once: jump the paused clock
/// past its interval, then hand back real time for the HTTP round trip.
async fn fire_rediscovery_schedule() {
    tokio::time::pause();
    tokio::time::advance(PAST_REDISCOVERY_INTERVAL).await;
    tokio::time::resume();
}

// spec: light-control/bridge-unreachable-at-startup-no-cache
#[tokio::test]
async fn unreachable_bridge_without_cache_zone_is_inactive_then_self_heals() {
    let _env = env_lock();
    captured_logs();
    let bridge = spawn_fake_bridge(false).await;
    route_https_to(&bridge);
    let dir = tempfile::tempdir().unwrap();
    let cfg = hue_boot_config(dir.path());
    assert!(!cfg.hue_groups_cache_path.exists());

    // Startup with the bridge down and no cache: the zone is registered …
    let rt = init_lights_runtime(&cfg)
        .await
        .expect("unreachable bridge without a cache is not fatal")
        .expect("lights runtime registered");
    let zone = rt.find_by_canonical("balcony").expect("balcony zone registered");
    let refused_at_boot = bridge.refused.load(Ordering::SeqCst);
    assert!(refused_at_boot > 0, "startup tried the bridge");

    // … but disabled: it refuses commands without reaching the bridge.
    assert!(
        matches!(zone.backend.set(LightCommand::Off).await, ZoneOutcome::AllFailed { .. }),
        "Hue zone is inactive while the bridge is down"
    );

    // A periodic re-discovery runs while the bridge is still down and fails.
    let deadline = Instant::now() + Duration::from_secs(30);
    while bridge.refused.load(Ordering::SeqCst) == refused_at_boot {
        assert!(Instant::now() < deadline, "periodic re-discovery never ran");
        fire_rediscovery_schedule().await;
        let settle = Instant::now() + Duration::from_secs(2);
        while Instant::now() < settle && bridge.refused.load(Ordering::SeqCst) == refused_at_boot {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    assert!(
        matches!(zone.backend.set(LightCommand::Off).await, ZoneOutcome::AllFailed { .. }),
        "still inactive after a failed re-discovery"
    );
    assert!(bridge.requests().is_empty(), "nothing reached the bridge yet");

    // The bridge returns: a later periodic discovery activates the SAME
    // registered zone — no restart.
    bridge.up.store(true, Ordering::SeqCst);
    let outcome = 'healed: loop {
        assert!(Instant::now() < deadline, "re-discovery never activated the zone");
        fire_rediscovery_schedule().await;
        let settle = Instant::now() + Duration::from_secs(2);
        while Instant::now() < settle {
            match zone.backend.set(LightCommand::Off).await {
                ZoneOutcome::AllFailed { .. } => {
                    tokio::time::sleep(Duration::from_millis(20)).await
                }
                other => break 'healed other,
            }
        }
    };
    match outcome {
        ZoneOutcome::Ok { partial_failures } => assert!(partial_failures.is_empty()),
        other => panic!("expected the self-healed zone to work, got {other:?}"),
    }
    let puts: Vec<_> = bridge
        .requests()
        .into_iter()
        .filter(|r| r.method == "PUT")
        .collect();
    assert_eq!(puts.len(), 1, "{puts:?}");
    assert_eq!(
        puts[0].path,
        format!("/clip/v2/resource/grouped_light/{BALCONY_GROUPED_LIGHT_ID}")
    );
}
