//! Degrade-path regressions for [`super::init`] — the boot behaviour when
//! Hue credentials or the bridge itself are unavailable. Kept in a sibling
//! file so `init.rs` stays comfortably under the decomposition line bound.

use super::init::init_lights_runtime_inner;

/// Regression for the from-scratch boot crash: a Hue zone is configured
/// but the app_key file is absent (paired out-of-band via `make pair-hue`,
/// not part of bootstrap). The orchestrator must DEGRADE — skip the Hue
/// zone, keep other backends, and boot — not refuse to start.
#[tokio::test]
async fn missing_hue_app_key_degrades_skipping_hue_keeping_shelly() {
    let dir = tempfile::tempdir().unwrap();
    let lights = dir.path().join("lights.yaml");
    std::fs::write(
        &lights,
        r#"zones:
- name: kitchen
  aliases: [the kitchen]
  backend: shelly
  devices:
  - ip: 192.168.2.197
    channel: 0
- name: balcony
  aliases: [outside]
  backend: hue
  hue_name: balcony
"#,
    )
    .unwrap();
    // app_key file deliberately does NOT exist.
    let missing_app_key = dir.path().join("hue-app-key.json");
    let cache = dir.path().join("hue-groups.json");

    let rt = init_lights_runtime_inner(&lights, &missing_app_key, &cache, None)
        .await
        .expect("missing Hue app_key must degrade, not error")
        .expect("the Shelly zone keeps lighting registered");

    assert!(
        rt.find_by_canonical("kitchen").is_some(),
        "Shelly zone retained when Hue is unavailable"
    );
    assert!(
        rt.find_by_canonical("balcony").is_none(),
        "Hue zone skipped when the app_key is missing"
    );
}

/// Regression for the boot crash (BREAKING spec change): a Hue zone is
/// configured, the app_key IS present, but the bridge is unreachable and
/// there is no groups cache. The orchestrator must DEGRADE — register
/// the Hue zone (inactive) plus any other backends and boot — not abort.
/// A later discovery (self-heal) activates the zone without a restart.
#[tokio::test]
async fn unreachable_bridge_no_cache_degrades_and_registers_zone() {
    let dir = tempfile::tempdir().unwrap();
    let lights = dir.path().join("lights.yaml");
    std::fs::write(
        &lights,
        r#"zones:
- name: kitchen
  aliases: [the kitchen]
  backend: shelly
  devices:
  - ip: 192.168.2.197
    channel: 0
- name: balcony
  aliases: [outside]
  backend: hue
  hue_name: balcony
"#,
    )
    .unwrap();
    // app_key present and valid, pointing at an unreachable bridge
    // (127.0.0.1:1 → connection refused, fast). No cache file.
    let app_key = dir.path().join("hue-app-key.json");
    std::fs::write(
        &app_key,
        r#"{"app_key":"valid-key","bridge_ip":"127.0.0.1"}"#,
    )
    .unwrap();
    let cache = dir.path().join("hue-groups.json");

    let rt = init_lights_runtime_inner(&lights, &app_key, &cache, None)
        .await
        .expect("unreachable bridge with no cache must degrade, not abort")
        .expect("zones are registered");

    // BOTH zones registered — the Hue zone is present (inactive) so it
    // self-heals; the Shelly zone works immediately.
    assert!(rt.find_by_canonical("kitchen").is_some());
    assert!(
        rt.find_by_canonical("balcony").is_some(),
        "degraded Hue zone is still registered (activates on self-heal)"
    );
}

/// All-Hue config with no app_key → every zone is skipped → no zones →
/// `Ok(None)` (skill not registered) and the orchestrator still boots.
#[tokio::test]
async fn hue_only_config_with_missing_app_key_returns_none() {
    let dir = tempfile::tempdir().unwrap();
    let lights = dir.path().join("lights.yaml");
    std::fs::write(
        &lights,
        r#"zones:
- name: balcony
  aliases: [outside]
  backend: hue
  hue_name: balcony
"#,
    )
    .unwrap();

    let rt = init_lights_runtime_inner(
        &lights,
        &dir.path().join("absent.json"),
        &dir.path().join("cache.json"),
        None,
    )
    .await
    .expect("missing Hue app_key must degrade, not error");

    assert!(
        rt.is_none(),
        "all-Hue config with no app_key resolves to zero zones"
    );
}

/// `.scratch/shelly-basic-auth/01`: credentials handed to init reach the
/// built Shelly zone, so a real relay request carries Basic auth.
#[tokio::test]
async fn shelly_credentials_flow_through_init_to_relay_requests() {
    use super::zone::{LightCommand, ZoneOutcome};
    use crate::config::ShellyCredentials;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/relay/0"))
        .and(header("authorization", "Basic YWRtaW46czNjcmV0"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    let addr = *server.address();

    let dir = tempfile::tempdir().unwrap();
    let lights = dir.path().join("lights.yaml");
    std::fs::write(
        &lights,
        format!(
            "zones:\n- name: kitchen\n  aliases: [the kitchen]\n  backend: shelly\n  devices:\n  - ip: {}\n    channel: 0\n    port: {}\n",
            addr.ip(),
            addr.port()
        ),
    )
    .unwrap();

    // Through the `&Config` entry point so both init pass-throughs are pinned.
    let mut cfg = crate::config::Config::test_default();
    cfg.lights_config_path = lights;
    cfg.hue_app_key_path = dir.path().join("absent.json");
    cfg.hue_groups_cache_path = dir.path().join("cache.json");
    cfg.shelly_credentials = Some(ShellyCredentials {
        username: "admin".into(),
        password: "s3cret".into(),
    });
    let rt = super::init::init_lights_runtime(&cfg)
        .await
        .unwrap()
        .expect("shelly zone registered");
    let zone = rt.find_by_canonical("kitchen").expect("kitchen zone");
    match zone.backend.set(LightCommand::On).await {
        ZoneOutcome::Ok { partial_failures } => assert!(partial_failures.is_empty()),
        other => panic!("expected Ok (auth sent), got {other:?}"),
    }
}

/// Mock Hue bridge (plain HTTP, stands in for `https://<bridge_ip>`) that
/// answers room discovery with `rooms` (name, grouped_light rid) and zone
/// discovery with no zones.
async fn hue_bridge_with_rooms(rooms: &[(&str, &str)]) -> wiremock::MockServer {
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let data: Vec<_> = rooms
        .iter()
        .map(|(name, rid)| {
            json!({
                "metadata": {"name": name},
                "services": [{"rtype": "grouped_light", "rid": rid}]
            })
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/clip/v2/resource/room"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": data})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/clip/v2/resource/zone"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": []})))
        .mount(&server)
        .await;
    server
}

/// Temp dir holding a one-Hue-zone `lights.yaml` and a valid app_key whose
/// bridge_ip is loopback (only used for the zone's command URL).
fn hue_zone_fixture(name: &str, hue_name: &str) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let lights = dir.path().join("lights.yaml");
    std::fs::write(
        &lights,
        format!("zones:\n- name: {name}\n  backend: hue\n  hue_name: {hue_name}\n"),
    )
    .unwrap();
    let app_key = dir.path().join("hue-app-key.json");
    std::fs::write(&app_key, r#"{"app_key":"test-key","bridge_ip":"127.0.0.1"}"#).unwrap();
    (dir, lights, app_key)
}

// spec: light-control/yaml-names-balcony-bridge-has-a-room-called-balcony
#[tokio::test]
async fn startup_builds_balcony_hue_zone_bound_to_bridge_room_uuid() {
    use super::init::init_lights_runtime_at;
    use super::zone::{LightCommand, ZoneOutcome};

    let bridge = hue_bridge_with_rooms(&[("Balcony", "abc-123")]).await;
    let (dir, lights, app_key) = hue_zone_fixture("Balcony", "Balcony");
    let cache = dir.path().join("hue-groups.json");

    let rt = init_lights_runtime_at(&lights, &app_key, &cache, None, Some(&bridge.uri()))
        .await
        .expect("a configured name present on the bridge must start")
        .expect("the Hue zone is registered");

    let zone = rt.find_by_canonical("balcony").expect("balcony zone");
    // Ready to dispatch: the command is sent to the bridge's grouped_light
    // resource for `abc-123` (the loopback :443 PUT then fails at transport,
    // which names the URL) rather than refused as "not yet discovered".
    match zone.backend.set(LightCommand::Off).await {
        ZoneOutcome::AllFailed { errors } => {
            let reason = &errors[0].reason;
            assert!(
                reason.contains("/clip/v2/resource/grouped_light/abc-123"),
                "zone must target grouped_light abc-123: {reason}"
            );
        }
        other => panic!("expected a transport failure naming the URL, got {other:?}"),
    }
}

// spec: light-control/configured-name-does-not-exist-on-the-bridge
#[tokio::test]
async fn startup_fails_naming_missing_hue_group_and_listing_bridge_names() {
    use super::init::init_lights_runtime_at;

    let bridge = hue_bridge_with_rooms(&[("Balcony", "abc-123"), ("Kitchen", "def-456")]).await;
    let (dir, lights, app_key) = hue_zone_fixture("garden", "Garden");
    let cache = dir.path().join("hue-groups.json");

    let Err(err) =
        init_lights_runtime_at(&lights, &app_key, &cache, None, Some(&bridge.uri())).await
    else {
        panic!("a configured name missing from a reachable bridge must abort startup");
    };
    let msg = format!("{err:#}");
    assert!(msg.contains("`Garden`"), "error names the missing group: {msg}");
    // The bridge map is keyed case-insensitively (lowercased).
    let listed = msg.to_lowercase();
    assert!(
        listed.contains("[balcony, kitchen]"),
        "error lists the names present on the bridge: {msg}"
    );
}

// spec: light-control/bridge-reachable-but-app-key-rejected-4xx-at-startup
#[tokio::test]
async fn startup_aborts_pointing_at_pairing_tool_when_bridge_rejects_app_key() {
    use super::init::init_lights_runtime_at;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let bridge = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&bridge)
        .await;
    let (dir, lights, app_key) = hue_zone_fixture("balcony", "Balcony");
    let cache = dir.path().join("hue-groups.json");

    let Err(err) =
        init_lights_runtime_at(&lights, &app_key, &cache, None, Some(&bridge.uri())).await
    else {
        panic!("a 4xx from the bridge during discovery must abort startup");
    };
    let msg = format!("{err:#}");
    assert!(msg.contains("make pair-hue"), "error points at the pairing tool: {msg}");
}
