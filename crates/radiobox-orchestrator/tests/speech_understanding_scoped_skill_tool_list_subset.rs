//! speech-understanding: every skill that makes a scoped LLM call sends the
//! model only tools that skill owns in the registered union.
//!
//! The registry mirrors `server.rs` (lights configured, so every scoped
//! caller is present). Ownership comes from each registered skill's
//! `tool_subset()`. Each scoped skill is then dispatched with an utterance
//! its own regex/parser cannot answer, against an "ollama" that records every
//! `/api/chat` body and answers with no tool call (the dispatch then fails,
//! which is irrelevant here: the request has already been sent).

mod http_common;

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::{env_guard, spawn_server, test_config, TestServer};
use radiobox_orchestrator::playback_memory::PlaybackMemory;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::control_lights::runtime::LightsRuntime;
use radiobox_orchestrator::skills::control_lights::{LightCommand, LightZone, ZoneOutcome};
use radiobox_orchestrator::skills::{
    BbcSkill, ControlLightsSkill, CourtesySkill, HelpCatalog, HelpSkill, MathsSkill,
    NowPlayingSkill, OrchestratorContext, PlaybackControlSkill, ReclaimSpeakerSkill,
    ShoppingListSkill, SkillRegistry, SpotifySkill, StopEverythingSkill, TimerSkill,
    WasteCollectionSkill, WeatherSkill, ZoneSwitchSkill,
};
use radiobox_orchestrator::spotify::SpotifyClient;
use radiobox_voice::skill::{Claim, Utterance};
use serde_json::{json, Value};

struct NoopZone;

#[async_trait]
impl LightZone for NoopZone {
    fn name(&self) -> &str {
        "kitchen"
    }
    async fn set(&self, _cmd: LightCommand) -> ZoneOutcome {
        ZoneOutcome::Ok {
            partial_failures: vec![],
        }
    }
}

/// "ollama" recording every chat body and answering with prose only, so no
/// scoped extraction succeeds and nothing downstream is reached.
async fn spawn_recording_ollama() -> (TestServer, Arc<Mutex<Vec<Value>>>) {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let router = Router::new()
        .route("/api/tags", get(|| async { Json(json!({ "models": [] })) }))
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let seen = seen.clone();
                async move {
                    seen.lock().unwrap().push(body);
                    Json(json!({
                        "message": { "role": "assistant", "content": "" },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    (spawn_server(router).await, bodies)
}

/// A token file that parses, so the Spotify client is not degraded and the
/// skill reaches its scoped call instead of the auth fast-fail.
fn spotify_client(dir: &tempfile::TempDir) -> Arc<SpotifyClient> {
    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state",
        })
        .to_string(),
    )
    .unwrap();
    Arc::new(SpotifyClient::from_token_file(token_path))
}

fn tool_names(tools: &[Value]) -> BTreeSet<String> {
    tools
        .iter()
        .map(|t| {
            t["function"]["name"]
                .as_str()
                .expect("tool has a name")
                .to_string()
        })
        .collect()
}

// spec: speech-understanding/scoped-skill-tool-list-is-a-subset-of-the-registered-union
#[tokio::test]
async fn every_scoped_skill_sends_only_its_own_registered_tools() {
    let _guard = env_guard();
    let (ollama, bodies) = spawn_recording_ollama().await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let runtime = Arc::new(
        LightsRuntime::build(vec![(
            vec!["kitchen".to_string()],
            Arc::new(NoopZone) as Arc<dyn LightZone>,
        )])
        .expect("lights runtime"),
    );
    let mut cfg = test_config();
    cfg.tts_enabled = false;
    let state = ServerState::new_with_lights(cfg, Some(runtime.clone())).expect("state");
    let ctx = OrchestratorContext::new(state);

    // The registered union, built as server.rs builds it.
    let mut b = SkillRegistry::builder()
        .skill(Box::new(CourtesySkill::new()))
        .skill(Box::new(NowPlayingSkill::new()))
        .skill(Box::new(PlaybackControlSkill::new()))
        .skill(Box::new(ZoneSwitchSkill::new()))
        .skill(Box::new(BbcSkill::new()))
        .skill(Box::new(SpotifySkill::new(
            spotify_client(&tmp),
            Arc::new(PlaybackMemory::new()),
        )))
        .skill(Box::new(ReclaimSpeakerSkill::new()))
        .skill(Box::new(StopEverythingSkill::new()))
        .skill(Box::new(TimerSkill::new()))
        .skill(Box::new(ShoppingListSkill::new()))
        .skill(Box::new(WeatherSkill::new()))
        .skill(Box::new(MathsSkill::new()))
        .skill(Box::new(WasteCollectionSkill::new()))
        .skill(Box::new(ControlLightsSkill::new(runtime.clone())));
    let help_catalog = Arc::new(HelpCatalog::from_skills(b.skills()));
    b = b.skill(Box::new(HelpSkill::new(help_catalog)));
    let registry = b.build();

    // tool name -> owning skill id, over the whole registered union.
    let mut owner: HashMap<String, &'static str> = HashMap::new();
    for skill in registry.dispatch_list() {
        for name in tool_names(&skill.tool_subset()) {
            let prev = owner.insert(name.clone(), skill.id());
            assert!(prev.is_none(), "tool {name} registered by two skills");
        }
    }

    // Every scoped caller, with an utterance its own fast path cannot answer.
    let scoped: [(&str, &str); 7] = [
        ("bbc", "something cheerful from the beeb"),
        ("timer", "uh the eggs thing"),
        ("shopping-list", "we are running low on the usual"),
        ("weather", "is it brolly time"),
        ("maths", "do the sum thing"),
        ("spotify", "that song I like"),
        ("control_lights", "make it cosy in here"),
    ];
    for (skill_id, text) in scoped {
        let skill = registry
            .dispatch_list()
            .iter()
            .find(|s| s.id() == skill_id)
            .unwrap_or_else(|| panic!("{skill_id} is registered"));
        bodies.lock().unwrap().clear();

        // WHEN the skill makes its scoped LLM call.
        let _ = skill
            .dispatch(&ctx, &Utterance::text(text), Claim::empty())
            .await;
        let sent = bodies.lock().unwrap().clone();
        assert!(!sent.is_empty(), "{skill_id}: no scoped LLM call was made");

        let own: BTreeSet<String> = owner
            .iter()
            .filter(|(_, o)| **o == skill_id)
            .map(|(n, _)| n.clone())
            .collect();
        for body in &sent {
            let tools = tool_names(body["tools"].as_array().map(Vec::as_slice).unwrap_or(&[]));
            assert!(!tools.is_empty(), "{skill_id}: scoped call carried no tools: {body}");
            // THEN the tool list is a subset of the tools that skill owns.
            assert!(
                tools.is_subset(&own),
                "{skill_id}: sent {tools:?}, owns {own:?}"
            );
            // AND it contains no tool registered under a different skill.
            for name in &tools {
                assert_eq!(
                    owner.get(name).copied(),
                    Some(skill_id),
                    "{skill_id}: sent {name}, which another skill (or none) registered"
                );
            }
        }
    }
}
