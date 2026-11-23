//! The real `ShellyZone` against wiremock relays (reached through the
//! `port` test seam): the Gen1 `GET /relay/<ch>?turn=on|off` it actually
//! issues, the concurrent fan-out across a zone's relays, and on/off still
//! driving the relay after a colour command was refused.

use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::Client;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::shelly::{ShellyDevice, ShellyZone};
use super::zone::{ColorTarget, LightCommand, LightState, LightZone, ZoneOutcome};

fn device_at(server: &MockServer, channel: u8) -> ShellyDevice {
    let addr = *server.address();
    ShellyDevice {
        ip: addr.ip(),
        channel,
        port: Some(addr.port()),
    }
}

async fn mount_relay(server: &MockServer, channel: u8, turn: &str, delay: Duration) {
    Mock::given(method("GET"))
        .and(path(format!("/relay/{channel}")))
        .and(query_param("turn", turn))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("{}")
                .set_delay(delay),
        )
        .mount(server)
        .await;
}

fn zone(devices: Vec<ShellyDevice>) -> ShellyZone {
    ShellyZone::new("kitchen".into(), devices, Arc::new(Client::new()), None)
}

/// The single request the relay received, as (method, path, query).
async fn only_request(server: &MockServer) -> (String, String, String) {
    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1, "expected exactly one relay request");
    let r = &reqs[0];
    (
        r.method.to_string(),
        r.url.path().to_string(),
        r.url.query().unwrap_or("").to_string(),
    )
}

async fn assert_set_issues_gen1_get(cmd: LightCommand, turn: &str) {
    let relay = MockServer::start().await;
    mount_relay(&relay, 0, turn, Duration::ZERO).await;
    match zone(vec![device_at(&relay, 0)]).set(cmd).await {
        ZoneOutcome::Ok { partial_failures } => assert!(partial_failures.is_empty()),
        other => panic!("expected Ok, got {other:?}"),
    }
    let (m, p, q) = only_request(&relay).await;
    assert_eq!(m, "GET");
    assert_eq!(p, "/relay/0");
    assert_eq!(q, format!("turn={turn}"));
}

// spec: light-control/on-command-to-a-gen1-shelly-device
#[tokio::test]
async fn zone_on_issues_gen1_get_relay_turn_on() {
    assert_set_issues_gen1_get(LightCommand::On, "on").await;
}

// spec: light-control/off-command-to-a-gen1-shelly-device
#[tokio::test]
async fn zone_off_issues_gen1_get_relay_turn_off() {
    assert_set_issues_gen1_get(LightCommand::Off, "off").await;
}

// spec: light-control/two-shelly-relays-in-one-zone-receive-the-command-in-parallel
#[tokio::test]
async fn two_relays_in_one_zone_are_called_concurrently() {
    // Each relay takes 1 s to answer: serial calls would take >= 2 s, a
    // concurrent fan-out about 1 s. 1.9 s leaves headroom for a loaded host
    // while still excluding sum(latency).
    let delay = Duration::from_millis(1000);
    let a = MockServer::start().await;
    let b = MockServer::start().await;
    mount_relay(&a, 0, "on", delay).await;
    mount_relay(&b, 0, "on", delay).await;
    let z = zone(vec![device_at(&a, 0), device_at(&b, 0)]);

    let started = Instant::now();
    let outcome = z.set(LightCommand::On).await;
    let elapsed = started.elapsed();

    match outcome {
        ZoneOutcome::Ok { partial_failures } => assert!(partial_failures.is_empty()),
        other => panic!("expected Ok, got {other:?}"),
    }
    assert_eq!(only_request(&a).await.2, "turn=on");
    assert_eq!(only_request(&b).await.2, "turn=on");
    assert!(
        elapsed < Duration::from_millis(1900),
        "zone took {elapsed:?}: relays were called serially (sum), not concurrently (max)"
    );
}

// spec: light-control/on-off-still-works-on-the-same-shelly-zone
#[tokio::test]
async fn on_after_refused_colour_still_turns_the_relay_on() {
    let relay = MockServer::start().await;
    mount_relay(&relay, 0, "on", Duration::ZERO).await;
    let z = zone(vec![device_at(&relay, 0)]);

    let colour = LightCommand::Set(LightState {
        color: Some(ColorTarget::Mirek(370)),
        brightness: Some(60),
        dynamic: false,
    });
    match z.set(colour).await {
        ZoneOutcome::Unsupported => {}
        other => panic!("expected Unsupported, got {other:?}"),
    }
    assert!(relay.received_requests().await.unwrap().is_empty());

    match z.set(LightCommand::On).await {
        ZoneOutcome::Ok { partial_failures } => assert!(partial_failures.is_empty()),
        other => panic!("expected Ok, got {other:?}"),
    }
    let (m, p, q) = only_request(&relay).await;
    assert_eq!((m.as_str(), p.as_str(), q.as_str()), ("GET", "/relay/0", "turn=on"));
}
