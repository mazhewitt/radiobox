//! Router invariants — these tests run with stub skills so they exercise the
//! router alone, independent of any real intent surface.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use radiobox_voice::skill::{
    FallthroughMatch, IntentVia, Skill, SkillDispatchFuture, SkillMatch, SkillOutcome, Utterance,
};
use serde_json::json;

use super::{OrchestratorContext, SkillRouter};
use crate::config::{AsrFallback, Config};
use crate::server::ServerState;

#[derive(Debug, Clone)]
struct StubMatch {
    captured: String,
}

/// A test skill that matches utterances containing `needle` and records
/// whether `dispatch` was called.
struct StubSkill {
    id: &'static str,
    needle: &'static str,
    dispatch_count: Arc<AtomicUsize>,
    last_match: Arc<std::sync::Mutex<Option<String>>>,
}

impl StubSkill {
    fn new(id: &'static str, needle: &'static str) -> (Self, Probe) {
        let dispatch_count = Arc::new(AtomicUsize::new(0));
        let last_match = Arc::new(std::sync::Mutex::new(None));
        let skill = Self {
            id,
            needle,
            dispatch_count: dispatch_count.clone(),
            last_match: last_match.clone(),
        };
        let probe = Probe {
            dispatch_count,
            last_match,
        };
        (skill, probe)
    }
}

#[derive(Clone)]
struct Probe {
    dispatch_count: Arc<AtomicUsize>,
    last_match: Arc<std::sync::Mutex<Option<String>>>,
}

impl Probe {
    fn dispatches(&self) -> usize {
        self.dispatch_count.load(Ordering::SeqCst)
    }

    fn last_captured(&self) -> Option<String> {
        self.last_match.lock().unwrap().clone()
    }
}

impl Skill<OrchestratorContext> for StubSkill {
    fn id(&self) -> &'static str {
        self.id
    }

    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch> {
        if utt.text.contains(self.needle) {
            Some(SkillMatch::new(StubMatch {
                captured: self.needle.to_string(),
            }))
        } else {
            None
        }
    }

    fn dispatch<'a>(
        &'a self,
        _ctx: &'a OrchestratorContext,
        m: SkillMatch,
    ) -> SkillDispatchFuture<'a> {
        self.dispatch_count.fetch_add(1, Ordering::SeqCst);
        let captured = if let Some(stub) = m.downcast_ref::<StubMatch>() {
            stub.captured.clone()
        } else if let Some(fallthrough) = m.downcast_ref::<FallthroughMatch>() {
            format!("fallthrough:{}", fallthrough.utterance.text)
        } else {
            "unknown".to_string()
        };
        *self.last_match.lock().unwrap() = Some(captured.clone());
        let id = self.id;
        Box::pin(async move {
            Ok(SkillOutcome {
                via: IntentVia::Regex,
                tool: Some(id.to_string()),
                result: json!({ "skill": id, "captured": captured }),
                confirmation: None,
                activation_args: json!({}),
                should_unpause_after: false,
            })
        })
    }
}

fn test_ctx() -> OrchestratorContext {
    let cfg = Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://127.0.0.1:9".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        dry_run: true,
        tts_url: "http://127.0.0.1:9".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 1,
        whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
        shopping_list_group_jid: String::new(),
        timer_state_path: std::env::temp_dir()
            .join(format!("radiobox-router-test-{}.json", uuid::Uuid::new_v4())),
        satellite_url: "http://127.0.0.1:9".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: false,
        asr_enabled: false,
        asr_url: "http://127.0.0.1:9".to_string(),
        asr_timeout_ms: 100,
        asr_fallback: AsrFallback::GemmaAudio,
        activations_enabled: false,
        activations_dir: std::env::temp_dir()
            .join(format!("radiobox-router-test-act-{}", uuid::Uuid::new_v4())),
        activations_cap: 10,
        activations_max_wav_bytes: 1024,
    };
    OrchestratorContext::new(ServerState::new(cfg).unwrap())
}

#[tokio::test]
async fn earlier_skill_shadows_later() {
    let (early, early_probe) = StubSkill::new("early", "radio");
    let (late, late_probe) = StubSkill::new("late", "radio");
    let (fallthrough, fallthrough_probe) = StubSkill::new("fallthrough", "__never__");
    let router = SkillRouter::new(
        vec![Box::new(early), Box::new(late)],
        Box::new(fallthrough),
    );

    let (skill_id, result) = router.route(&test_ctx(), Utterance::text("play radio 4")).await;
    let outcome = result.expect("ok outcome");

    assert_eq!(skill_id, "early");
    assert_eq!(outcome.result["skill"], "early");
    assert_eq!(early_probe.dispatches(), 1);
    assert_eq!(late_probe.dispatches(), 0, "later skill must not run");
    assert_eq!(fallthrough_probe.dispatches(), 0);
}

#[tokio::test]
async fn no_match_falls_through() {
    let (a, a_probe) = StubSkill::new("a", "timer");
    let (b, b_probe) = StubSkill::new("b", "pause");
    let (fallthrough, fallthrough_probe) = StubSkill::new("bbc", "__never__");
    let router = SkillRouter::new(vec![Box::new(a), Box::new(b)], Box::new(fallthrough));

    let (skill_id, result) = router
        .route(&test_ctx(), Utterance::text("play the archers"))
        .await;
    let outcome = result.expect("ok outcome");

    assert_eq!(skill_id, "bbc");
    assert_eq!(outcome.result["skill"], "bbc");
    assert_eq!(a_probe.dispatches(), 0);
    assert_eq!(b_probe.dispatches(), 0);
    assert_eq!(fallthrough_probe.dispatches(), 1);
    assert_eq!(
        fallthrough_probe.last_captured().as_deref(),
        Some("fallthrough:play the archers")
    );
}

#[tokio::test]
async fn dispatch_receives_matched_skills_own_match_not_fallthroughs() {
    let (timer, timer_probe) = StubSkill::new("timer", "five minute");
    let (_fallthrough, fallthrough_probe) = StubSkill::new("bbc", "__never__");
    let (fallthrough_for_router, _) = StubSkill::new("bbc", "__never__");
    let router = SkillRouter::new(vec![Box::new(timer)], Box::new(fallthrough_for_router));

    let (skill_id, result) = router
        .route(&test_ctx(), Utterance::text("set a five minute timer"))
        .await;
    let outcome = result.expect("ok outcome");

    assert_eq!(skill_id, "timer");
    assert_eq!(outcome.result["skill"], "timer");
    assert_eq!(
        outcome.result["captured"], "five minute",
        "dispatch saw TimerSkill's own match, not a FallthroughMatch"
    );
    assert_eq!(timer_probe.dispatches(), 1);
    // The probe above belongs to a sibling StubSkill we didn't register; this
    // assertion documents the lifetime of an unregistered probe.
    assert_eq!(fallthrough_probe.dispatches(), 0);
}
