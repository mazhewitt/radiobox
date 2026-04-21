#[path = "common.rs"]
mod common;

use radiobox_orchestrator::tier2_api;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::playback::PlaybackTarget;
use radiobox_common::types::ContentType;

fn test_config() -> Config {
    Config {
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
        "https://a.files.bbci.co.uk/media/live/manifesto/audio/simulcast/hls/uk/sbr_high/ak/bbc_radio_fourfm.m3u8"
    );
}

#[tokio::test]
async fn test_live_radio_works_for_other_stations() {
    let cfg = test_config();
    let stations = [
        ("bbc_radio_one", "radio 1"),
        ("bbc_6music", "6 music"),
        ("bbc_world_service", "world service"),
    ];

    for (station_id, name) in stations {
        let resolved = tier2_api::resolve_live_radio(&cfg, station_id, name).await.unwrap();
        assert!(resolved.stream_url.contains(station_id));
        assert!(resolved.stream_url.ends_with(".m3u8"));
    }
}
