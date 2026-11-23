//! light-control: an Off command on a real `HueZone` whose grouped_light
//! UUID is resolved goes out as ONE request — PUT over HTTPS to
//! `<bridge_ip>/clip/v2/resource/grouped_light/<id>`, body `{"on":{"on":false}}`,
//! `hue-application-key` header — observed at a fake bridge.

mod hue_bridge_common;

use std::sync::{Arc, RwLock};

use hue_bridge_common::{spawn_fake_bridge, BALCONY_GROUPED_LIGHT_ID};
use radiobox_orchestrator::skills::control_lights::hue::{GroupEntry, SharedGroups};
use radiobox_orchestrator::skills::control_lights::{
    HueGroupsCache, HueZone, LightCommand, LightZone, ZoneOutcome,
};
use serde_json::json;

// spec: light-control/off-command-to-a-hue-group
#[tokio::test]
async fn hue_off_puts_on_false_with_app_key_to_resolved_grouped_light() {
    let bridge = spawn_fake_bridge(true).await;
    let groups: SharedGroups = Arc::new(RwLock::new(HueGroupsCache::default()));
    groups.write().unwrap().groups.insert(
        "balcony".into(),
        GroupEntry {
            grouped_light_id: BALCONY_GROUPED_LIGHT_ID.into(),
            kind: "room".into(),
        },
    );
    let zone = HueZone::new(
        "balcony".into(),
        "127.0.0.1".parse().unwrap(),
        "balcony".into(),
        "app-key-123".into(),
        bridge.client.clone(),
        groups,
    );

    match zone.set(LightCommand::Off).await {
        ZoneOutcome::Ok { partial_failures } => assert!(partial_failures.is_empty()),
        other => panic!("expected Ok from the bridge, got {other:?}"),
    }

    let requests = bridge.requests();
    assert_eq!(requests.len(), 1, "exactly one request: {requests:?}");
    let req = &requests[0];
    assert_eq!(
        req.connect_target, "127.0.0.1:443",
        "https to the configured bridge IP"
    );
    assert_eq!(req.method, "PUT");
    assert_eq!(
        req.path,
        format!("/clip/v2/resource/grouped_light/{BALCONY_GROUPED_LIGHT_ID}")
    );
    assert_eq!(req.header("hue-application-key"), Some("app-key-123"));
    assert_eq!(req.json_body(), json!({"on": {"on": false}}));
}
