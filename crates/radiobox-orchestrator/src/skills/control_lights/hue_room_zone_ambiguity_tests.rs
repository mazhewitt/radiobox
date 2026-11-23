//! Startup group discovery against a mock bridge whose room and zone share
//! a name: boot must abort with an error that explains the ambiguity and
//! tells the operator to rename one in the Hue app.

use reqwest::Client;
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::hue::build_groups_map_at;

async fn mount_group(server: &MockServer, kind: &str, name: &str, rid: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/clip/v2/resource/{kind}")))
        .and(header("hue-application-key", "test-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                {
                    "metadata": {"name": name},
                    "services": [{"rtype": "grouped_light", "rid": rid}]
                }
            ]
        })))
        .mount(server)
        .await;
}

// spec: light-control/same-name-resolves-to-both-a-room-and-a-zone
#[tokio::test]
async fn startup_aborts_when_room_and_zone_share_a_name() {
    let server = MockServer::start().await;
    mount_group(&server, "room", "Living", "room-gl").await;
    mount_group(&server, "zone", "Living", "zone-gl").await;
    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("hue-groups.json");

    let result = build_groups_map_at(
        &Client::new(),
        &server.uri(),
        "127.0.0.1",
        "test-key",
        &cache_path,
    )
    .await;

    let Err(err) = result else {
        panic!("ambiguous room/zone name must abort startup");
    };
    let msg = format!("{err:#}");
    assert!(
        msg.contains("both a room and a zone named `Living`"),
        "error must explain the ambiguity: {msg}"
    );
    assert!(
        msg.contains("rename one in the Hue app"),
        "error must tell the operator to rename one in the Hue app: {msg}"
    );
    assert!(
        !cache_path.exists(),
        "an ambiguous map must not be persisted as the cache"
    );
}
