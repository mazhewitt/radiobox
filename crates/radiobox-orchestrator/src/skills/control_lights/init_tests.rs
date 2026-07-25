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

    let rt = init_lights_runtime_inner(&lights, &missing_app_key, &cache)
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

    let rt = init_lights_runtime_inner(&lights, &app_key, &cache)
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
    )
    .await
    .expect("missing Hue app_key must degrade, not error");

    assert!(
        rt.is_none(),
        "all-Hue config with no app_key resolves to zero zones"
    );
}
