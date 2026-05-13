//! Router invariants — these tests run with stub skills so they exercise
//! the router alone, independent of any real intent surface.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillOutcome, Utterance,
};
use serde_json::json;

use super::{OrchestratorContext, SkillRouter};
use crate::config::{AsrFallback, Config};
use crate::server::ServerState;

/// A test skill that matches utterances containing `needle` and records
/// whether `try_dispatch` produced an outcome.
struct StubSkill {
    id: &'static str,
    needle: &'static str,
    /// When true, this skill is the fallthrough — it produces an outcome
    /// even when the needle doesn't match (mirroring `BbcSkill`'s LLM
    /// path).
    fallthrough: bool,
    dispatch_count: Arc<AtomicUsize>,
    last_captured: Arc<std::sync::Mutex<Option<String>>>,
}

impl StubSkill {
    fn new(id: &'static str, needle: &'static str) -> (Self, Probe) {
        Self::with_role(id, needle, false)
    }

    fn fallthrough(id: &'static str) -> (Self, Probe) {
        Self::with_role(id, "__never__", true)
    }

    fn with_role(id: &'static str, needle: &'static str, fallthrough: bool) -> (Self, Probe) {
        let dispatch_count = Arc::new(AtomicUsize::new(0));
        let last_captured = Arc::new(std::sync::Mutex::new(None));
        let skill = Self {
            id,
            needle,
            fallthrough,
            dispatch_count: dispatch_count.clone(),
            last_captured: last_captured.clone(),
        };
        let probe = Probe {
            dispatch_count,
            last_captured,
        };
        (skill, probe)
    }
}

#[derive(Clone)]
struct Probe {
    dispatch_count: Arc<AtomicUsize>,
    last_captured: Arc<std::sync::Mutex<Option<String>>>,
}

impl Probe {
    fn dispatches(&self) -> usize {
        self.dispatch_count.load(Ordering::SeqCst)
    }

    fn last_captured(&self) -> Option<String> {
        self.last_captured.lock().unwrap().clone()
    }
}

#[async_trait]
impl Skill<OrchestratorContext> for StubSkill {
    fn id(&self) -> &'static str {
        self.id
    }

    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let needle_hit = utt.text.contains(self.needle);
        let captured = if needle_hit {
            self.needle.to_string()
        } else if self.fallthrough {
            format!("fallthrough:{}", utt.text)
        } else {
            return None;
        };

        self.dispatch_count.fetch_add(1, Ordering::SeqCst);
        *self.last_captured.lock().unwrap() = Some(captured.clone());

        let id = self.id;
        Some(Ok(SkillOutcome {
            via: IntentVia::Regex,
            tool: Some(id.to_string()),
            result: json!({ "skill": id, "captured": captured }),
            confirmation: None,
            activation_args: json!({}),
            should_unpause_after: false,
            attributed_skill: None,
        }))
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
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir()
            .join(format!("radiobox-router-test-prefs-{}.json", uuid::Uuid::new_v4())),
    };
    OrchestratorContext::new(ServerState::new(cfg).unwrap())
}

#[tokio::test]
async fn earlier_skill_shadows_later() {
    let (early, early_probe) = StubSkill::new("early", "radio");
    let (late, late_probe) = StubSkill::new("late", "radio");
    let (fallthrough, fallthrough_probe) = StubSkill::fallthrough("bbc");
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
    let (fallthrough, fallthrough_probe) = StubSkill::fallthrough("bbc");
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
async fn matched_skill_sees_its_own_utterance() {
    let (timer, timer_probe) = StubSkill::new("timer", "five minute");
    let (fallthrough, fallthrough_probe) = StubSkill::fallthrough("bbc");
    let router = SkillRouter::new(vec![Box::new(timer)], Box::new(fallthrough));

    let (skill_id, result) = router
        .route(&test_ctx(), Utterance::text("set a five minute timer"))
        .await;
    let outcome = result.expect("ok outcome");

    assert_eq!(skill_id, "timer");
    assert_eq!(outcome.result["skill"], "timer");
    assert_eq!(
        outcome.result["captured"], "five minute",
        "timer skill claimed via its own needle, not a fallthrough capture"
    );
    assert_eq!(timer_probe.dispatches(), 1);
    assert_eq!(fallthrough_probe.dispatches(), 0);
}
