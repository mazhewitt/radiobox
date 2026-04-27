#[path = "common.rs"]
mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::thread;
use std::time::{Duration, Instant};

use radiobox_orchestrator::tier2_api;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::playback::PlaybackTarget;
use radiobox_orchestrator::resolve;
use radiobox_common::types::ContentType;

const LIVE_DASH_MPD_BASE: &str = "https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/uk/pc_hd_abr_v2/aks";

fn test_config() -> Config {
    Config {
        http_listen: "127.0.0.1:0".to_string(),
        vm_service_url: "http://localhost:3000".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        playback_target: PlaybackTarget::DryRun,
    }
}

#[tokio::test]
async fn test_live_radio_deterministic_resolution() {
    let cfg = test_config();
    let station_id = "bbc_radio_fourfm";
    let name = "radio4";
    
    let resolved = tier2_api::resolve_live_radio(&cfg, station_id, name).await.unwrap();
    
    assert_eq!(resolved.content_type, ContentType::LiveRadio);
    assert_eq!(resolved.title, name);
    assert_eq!(
        resolved.stream_url,
        format!("{LIVE_DASH_MPD_BASE}/bbc_radio_fourfm.mpd")
    );
}

#[tokio::test]
async fn test_live_radio_works_for_other_stations() {
    let cfg = test_config();
    let stations = [
        ("bbc_radio_two", "radio 2"),
        ("bbc_6music", "6 music"),
        ("bbc_world_service", "world service"),
    ];

    for (station_id, name) in stations {
        let resolved = tier2_api::resolve_live_radio(&cfg, station_id, name).await.unwrap();
        assert_eq!(resolved.stream_url, format!("{LIVE_DASH_MPD_BASE}/{station_id}.mpd"));
    }
}

#[tokio::test]
async fn test_live_radio_resolution_skips_vm_health_when_tier2_succeeds() {
    let (mock_url, hit_count, server) = start_counting_vm_service();
    let cfg = Config {
        http_listen: "127.0.0.1:0".to_string(),
        vm_service_url: mock_url,
        socks_proxy: None,
        vm_ssh: None,
        playback_target: PlaybackTarget::DryRun,
    };

    let resolved = resolve::resolve(&cfg, ContentType::LiveRadio, "radio4")
        .await
        .unwrap();

    server.join().expect("mock vm-service thread panicked");

    assert_eq!(resolved.stream_url, format!("{LIVE_DASH_MPD_BASE}/bbc_radio_fourfm.mpd"));
    assert_eq!(
        hit_count.load(Ordering::SeqCst),
        0,
        "expected Tier 2 live-radio resolution to return without probing vm-service /health",
    );
}

fn start_counting_vm_service() -> (String, Arc<AtomicUsize>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("failed to bind mock vm-service");
    listener
        .set_nonblocking(true)
        .expect("failed to set mock vm-service nonblocking");
    let addr = listener.local_addr().expect("failed to read mock address");
    let hit_count = Arc::new(AtomicUsize::new(0));
    let hit_count_clone = Arc::clone(&hit_count);

    let handle = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_millis(400);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    hit_count_clone.fetch_add(1, Ordering::SeqCst);

                    let mut buf = [0_u8; 1024];
                    let _ = stream.read(&mut buf);

                    let body = r#"{"vpn":{"connected":false,"detected_country":null,"last_check":"2026-04-23T18:00:00Z"},"browser":{"running":false}}"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body,
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    (format!("http://{addr}"), hit_count, handle)
}
