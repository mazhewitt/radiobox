//! End-to-end utterance tests for [`super::ControlLightsSkill`]: a spoken
//! lights command goes through the skill's real `claim` + `dispatch`
//! (regex `match_intent`, `colour::resolve`, `dispatch_zone`) and the test
//! observes both the command the zone received and the confirmation text
//! Piper was asked to speak.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::routing::post;
use axum::{Json, Router};
use radiobox_voice::skill::{Skill, Utterance};
use serde_json::{json, Value};

use super::colour::hex_to_xy;
use super::tests_common::{fixture_zone, lights_ctx_with_tts, runtime_with};
use super::zone::{ColorTarget, LightCommand, LightState};
use super::ControlLightsSkill;

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

/// Piper stub recording the text of every `/speak` body.
async fn piper_stub() -> (String, Arc<Mutex<Vec<String>>>) {
    let texts = Arc::new(Mutex::new(Vec::new()));
    let tracked = texts.clone();
    let router = Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                tracked
                    .lock()
                    .unwrap()
                    .push(body["text"].as_str().unwrap_or("").to_string());
                Json(json!({
                    "success": true, "duration_ms": 1, "audio_out": "default",
                    "voice": "v", "chars": 1,
                }))
            }
        }),
    );
    (serve(router).await, texts)
}

/// Satellite stub: accepts `/cancel-ack` so the detached cancel succeeds.
async fn satellite_stub() -> String {
    let router = Router::new().route("/cancel-ack", post(|| async { axum::http::StatusCode::OK }));
    serve(router).await
}

/// Poll (bounded) until Piper has received a `/speak` body.
async fn spoken(texts: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        {
            let t = texts.lock().unwrap();
            if !t.is_empty() {
                return t.clone();
            }
        }
        assert!(Instant::now() < deadline, "Piper never received /speak");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Say `text` to a skill whose only zone is `zone` (aliases `aliases`):
/// the skill must claim it through its regex and dispatch it successfully.
/// Returns the commands the zone received and the spoken confirmation.
async fn say(zone: &str, aliases: Vec<&str>, text: &str) -> (Vec<LightCommand>, Vec<String>) {
    let (piper_url, texts) = piper_stub().await;
    let sat_url = satellite_stub().await;
    let (backend, log) = fixture_zone(zone);
    let skill = ControlLightsSkill::new(Arc::new(runtime_with(vec![(
        aliases.clone(),
        backend.clone(),
    )])));
    let ctx = lights_ctx_with_tts(runtime_with(vec![(aliases, backend)]), piper_url, sat_url);
    let utt = Utterance::text(text);
    let claim = skill.claim(&ctx, &utt).await.expect("the skill claims the utterance");
    let outcome = skill.dispatch(&ctx, &utt, claim).await.expect("dispatch succeeds");
    assert_eq!(outcome.result["success"], true);
    let spoken = spoken(&texts).await;
    let logged = log.lock().unwrap().clone();
    (logged, spoken)
}

fn xy_of(cmd: &LightCommand) -> (f64, f64) {
    match cmd {
        LightCommand::Set(LightState {
            color: Some(ColorTarget::Xy { x, y }),
            ..
        }) => (*x, *y),
        other => panic!("expected an xy colour command, got {other:?}"),
    }
}

// spec: light-control/on-maps-to-set-true
#[tokio::test]
async fn kitchen_lights_on_turns_the_kitchen_zone_on() {
    let (logged, spoken) = say("kitchen", vec!["kitchen"], "kitchen lights on").await;
    assert!(
        matches!(logged.as_slice(), [LightCommand::On]),
        "exactly one On command to the kitchen zone: {logged:?}"
    );
    assert_eq!(spoken, vec!["kitchen lights on".to_string()]);
}

// spec: light-control/off-maps-to-set-false
#[tokio::test]
async fn kitchen_lights_off_turns_the_kitchen_zone_off() {
    let (logged, spoken) = say("kitchen", vec!["kitchen"], "kitchen lights off").await;
    assert!(
        matches!(logged.as_slice(), [LightCommand::Off]),
        "exactly one Off command to the kitchen zone: {logged:?}"
    );
    assert_eq!(spoken, vec!["kitchen lights off".to_string()]);
}

// spec: light-control/verbose-input-is-trimmed-to-canonical-slots
#[tokio::test]
async fn verbose_warm_white_is_trimmed_and_confirmed_canonically() {
    let (logged, spoken) = say(
        "balcony",
        vec!["balcony"],
        "set the balcony lights to really bright warm white because we are eating",
    )
    .await;
    match logged.as_slice() {
        [LightCommand::Set(LightState {
            color: Some(ColorTarget::Mirek(m)),
            brightness: Some(b),
            ..
        })] => {
            assert!((360..=380).contains(m), "warm white mirek ~370, got {m}");
            assert!((80..=90).contains(b), "high brightness ~85%, got {b}");
        }
        other => panic!("expected one warm-white Set, got {other:?}"),
    }
    assert_eq!(
        spoken,
        vec!["Setting the balcony lights to bright warm white.".to_string()]
    );
}

// spec: light-control/conflicting-cues-resolve-in-favour-of-the-colour-noun
#[tokio::test]
async fn cold_amber_selects_amber_and_confirms_amber() {
    let (logged, spoken) = say("balcony", vec!["balcony"], "set the balcony lights to cold amber").await;
    assert_eq!(logged.len(), 1, "one command: {logged:?}");
    let (x, y) = xy_of(&logged[0]);
    let (ax, ay) = hex_to_xy("#FFBF00").unwrap();
    assert!((x - ax).abs() < 1e-9 && (y - ay).abs() < 1e-9, "amber xy, got ({x}, {y})");
    assert_eq!(
        spoken,
        vec!["Setting the balcony lights to amber.".to_string()]
    );
}

// spec: light-control/qualified-w3c-colour-name-keeps-its-qualifier
#[tokio::test]
async fn light_cyan_keeps_its_qualifier_in_command_and_confirmation() {
    let (logged, spoken) = say(
        "play area",
        vec!["play area"],
        "set the play area lights to light cyan",
    )
    .await;
    assert_eq!(logged.len(), 1, "one command: {logged:?}");
    let (x, y) = xy_of(&logged[0]);
    let (lx, ly) = hex_to_xy("#E0FFFF").unwrap();
    let (cx, cy) = hex_to_xy("#00FFFF").unwrap();
    assert!((x - lx).abs() < 1e-9 && (y - ly).abs() < 1e-9, "light cyan xy, got ({x}, {y})");
    assert!((x - cx).abs() > 1e-3 || (y - cy).abs() > 1e-3, "distinct from bare cyan");
    assert_eq!(
        spoken,
        vec!["Setting the play area lights to light cyan.".to_string()]
    );
}
