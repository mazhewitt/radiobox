//! skill-routing: `MathsSkill` never claims at the regex layer (a maths
//! turn is `picker_routed`), and its scoped Gemma fallback sends ONLY the
//! maths tools (`calculate`, `convert`) on the wire.
//!
//! Own test binary: the scoped fallback reads `OLLAMA_BASE_URL` from the
//! process environment, so it is pointed at a capturing mock here, away
//! from lib tests that set the same variable.

mod http_common;

use async_trait::async_trait;
use http_common::{env_guard, test_config};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{
    MathsSkill, OrchestratorContext, PickerConfig, RoutePath, SkillRouter,
};
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
};
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Fallthrough;

static FALLTHROUGH_MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: false,
    picker_advertised: false,
    aggregator_order: Some(0),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for Fallthrough {
    fn id(&self) -> &'static str {
        "llm-fallthrough"
    }
    fn manifest(&self) -> &'static SkillManifest {
        &FALLTHROUGH_MANIFEST
    }
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }
    async fn dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
        _claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        Ok(SkillOutcome {
            reply_text: None,
            via: IntentVia::Regex,
            tool: None,
            result: json!({ "skill": "llm-fallthrough" }),
            confirmation: None,
            activation_args: json!({}),
            attributed_skill: None,
            follow_up: None,
        })
    }
}

// spec: skill-routing/mathsskill-never-claims-at-the-regex-layer
#[tokio::test]
async fn maths_claim_is_none_for_every_utterance() {
    let ctx = OrchestratorContext::new(ServerState::new(test_config()).expect("state"));
    let skill = MathsSkill::new();
    for text in [
        "what's 2 plus 2",
        "calculate 15 percent of 80",
        "convert 3 cups of flour to grams",
        "how many ounces in 200 grams",
        "triple 7",
        "play radio 4",
        "stop",
        "what's the weather",
        "",
    ] {
        assert!(
            skill.claim(&ctx, &Utterance::text(text)).await.is_none(),
            "maths claimed {text:?}"
        );
    }
}

// spec: skill-routing/mathsskill-never-claims-at-the-regex-layer
// spec: skill-routing/maths-scoped-dispatch-carries-only-maths-tools
#[tokio::test]
async fn maths_turn_is_picker_routed_and_scoped_request_carries_only_maths_tools() {
    let _guard = env_guard();

    let picker = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": { "content": "maths" }
        })))
        .mount(&picker)
        .await;

    // Parser miss ("euros" is no unit) -> scoped Gemma fallback.
    let scoped = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": {
                "role": "assistant",
                "tool_calls": [{ "function": {
                    "name": "convert",
                    "arguments": {
                        "value": 100,
                        "from_unit": "pounds",
                        "to_unit": "euros",
                        "heard_text": "how many euros in 100 pounds"
                    }
                }}]
            },
            "done": true,
            "done_reason": "stop"
        })))
        .mount(&scoped)
        .await;
    std::env::set_var("OLLAMA_BASE_URL", scoped.uri());

    let ctx = OrchestratorContext::new(ServerState::new(test_config()).expect("state"));
    let advertised: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(MathsSkill::new())];
    let mut cfg = PickerConfig::llm("llm-fallthrough");
    cfg.voice_config.ollama_base_url = picker.uri();
    let router = SkillRouter::new(vec![Box::new(MathsSkill::new())], Box::new(Fallthrough))
        .with_picker(&advertised, cfg);

    let result = router
        .route(&ctx, Utterance::text("how many euros in 100 pounds"))
        .await;

    assert_eq!(result.skill_id, "maths");
    assert_eq!(result.route_path, RoutePath::PickerRouted);
    assert_eq!(result.route_path.as_str(), "picker_routed");
    assert_eq!(result.picker_pick.as_deref(), Some("maths"));

    let requests = scoped.received_requests().await.expect("recorded");
    assert_eq!(requests.len(), 1, "exactly one scoped fallback chat call");
    let body: Value = serde_json::from_slice(&requests[0].body).expect("json body");
    let mut names: Vec<&str> = body["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["function"]["name"].as_str().expect("tool name"))
        .collect();
    names.sort_unstable();
    assert_eq!(names, vec!["calculate", "convert"], "{body}");
    let serialised = body["tools"].to_string();
    for other in ["weather_query", "play_live_radio", "start_timer"] {
        assert!(!serialised.contains(other), "{other} leaked into {serialised}");
    }
}
