//! Request-shape and ordering tests for `SpotifyClient` playback verbs:
//! transfer-before-play routing in `play_context`, and the no-body
//! `next` / `restart_track` calls. Wired in from `playback.rs` via `#[path]`.

use serde_json::{json, Value};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::tests_common::{build_client, setup_with_device, standard_search_setup};
use super::super::ContextKind;

/// Mount a devices list, a 204 transfer and a 204 play on `api`.
async fn mount_devices_transfer_and_play(api: &MockServer, devices: Value) {
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(devices))
        .mount(api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .mount(api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .mount(api)
        .await;
}

/// The PUT requests the API received, in arrival order, as
/// (path, device_id query param, JSON body).
async fn received_puts(api: &MockServer) -> Vec<(String, Option<String>, Value)> {
    api.received_requests()
        .await
        .expect("request recording on")
        .into_iter()
        .filter(|r| r.method.as_str() == "PUT")
        .map(|r| {
            let device_id = r
                .url
                .query_pairs()
                .find(|(k, _)| k == "device_id")
                .map(|(_, v)| v.into_owned());
            let body = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
            (r.url.path().to_string(), device_id, body)
        })
        .collect()
}

// spec: spotify-playback/transfer-always-precedes-play-regardless-of-reported-is-active
#[tokio::test]
async fn play_context_transfers_then_plays_same_device_whether_active_or_not() {
    for reported_active in [true, false] {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        mount_devices_transfer_and_play(
            &api,
            json!({ "devices": [
                {"id": "kitchen-id", "name": "Radiobox", "is_active": reported_active, "type": "Speaker"}
            ]}),
        )
        .await;

        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let device = client
            .lookup_device_by_name("Radiobox")
            .await
            .expect("lookup ok")
            .expect("Radiobox present");
        assert_eq!(device.is_active, reported_active);
        client
            .play_context("spotify:album:ALB1", &ContextKind::Album, &device)
            .await
            .expect("play_context");

        let puts = received_puts(&api).await;
        assert_eq!(
            puts,
            vec![
                (
                    "/v1/me/player".to_string(),
                    None,
                    json!({ "device_ids": ["kitchen-id"], "play": false }),
                ),
                (
                    "/v1/me/player/play".to_string(),
                    Some("kitchen-id".to_string()),
                    json!({ "context_uri": "spotify:album:ALB1" }),
                ),
            ],
            "is_active={reported_active}: transfer must precede play on the same device"
        );
    }
}

// spec: spotify-playback/forced-focus-on-another-device-still-routes-playback-to-radiobox
#[tokio::test]
async fn play_context_with_phone_focused_transfers_to_radiobox_before_play() {
    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    mount_devices_transfer_and_play(
        &api,
        json!({ "devices": [
            {"id": "phone-id", "name": "iPhone", "is_active": true, "type": "Smartphone"},
            {"id": "kitchen-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}
        ]}),
    )
    .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    let device = client
        .lookup_device_by_name("Radiobox")
        .await
        .expect("lookup ok")
        .expect("Radiobox present");
    client
        .play_context("spotify:artist:KILLERS", &ContextKind::Artist, &device)
        .await
        .expect("play_context");

    let puts = received_puts(&api).await;
    assert_eq!(
        puts,
        vec![
            (
                "/v1/me/player".to_string(),
                None,
                json!({ "device_ids": ["kitchen-id"], "play": false }),
            ),
            (
                "/v1/me/player/play".to_string(),
                Some("kitchen-id".to_string()),
                json!({ "context_uri": "spotify:artist:KILLERS" }),
            ),
        ],
        "focus must land on the Radiobox (kitchen librespot) device before play, never the phone"
    );
}

/// Assert exactly one `verb` request reached `api_path` with `expected_query`
/// and an empty body.
async fn assert_single_bodyless(
    api: &MockServer,
    verb: &str,
    api_path: &str,
    expected_query: &[(&str, &str)],
) {
    let hits: Vec<_> = api
        .received_requests()
        .await
        .expect("request recording on")
        .into_iter()
        .filter(|r| r.method.as_str() == verb && r.url.path() == api_path)
        .collect();
    assert_eq!(hits.len(), 1, "exactly one {verb} {api_path}");
    let req = &hits[0];
    assert!(req.body.is_empty(), "{verb} {api_path} must carry no body");
    let query: Vec<(String, String)> = req.url.query_pairs().into_owned().collect();
    for (k, v) in expected_query {
        assert!(
            query.iter().any(|(qk, qv)| qk == k && qv == v),
            "missing {k}={v} in {query:?}"
        );
    }
}

// spec: spotify-playback/skip-succeeds-against-a-live-spotify-session
#[tokio::test]
async fn next_posts_bodyless_to_next_with_resolved_device_and_204_is_ok() {
    let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;
    Mock::given(method("POST"))
        .and(path("/v1/me/player/next"))
        .and(query_param("device_id", "kitchen-id"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    client.next().await.expect("next returns Ok on 204");

    assert_single_bodyless(&api, "POST", "/v1/me/player/next", &[("device_id", "kitchen-id")])
        .await;
}

// spec: spotify-playback/restart-succeeds-against-an-active-spotify-track
#[tokio::test]
async fn restart_track_puts_bodyless_seek_zero_with_resolved_device_and_204_is_ok() {
    let (_dir, token_path, accounts, api) = setup_with_device("kitchen-id", "Radiobox").await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/seek"))
        .and(query_param("position_ms", "0"))
        .and(query_param("device_id", "kitchen-id"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&api)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    client.restart_track().await.expect("restart_track returns Ok on 204");

    assert_single_bodyless(
        &api,
        "PUT",
        "/v1/me/player/seek",
        &[("position_ms", "0"), ("device_id", "kitchen-id")],
    )
    .await;
}
