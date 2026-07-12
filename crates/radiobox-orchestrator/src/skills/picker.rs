//! Private picker subcomponent of [`super::SkillRouter`].
//!
//! When no registered skill claims an utterance, the router invokes
//! [`Picker::pick`] with the list of advertised skill ids + descriptions
//! and gets back a single id (or "invalid response" → router falls
//! through to the aggregator).
//!
//! The picker has three mechanisms, configured via [`PickerKind`]:
//! - `Llm`: send a short text-only prompt to `gemma4:e4b`, parse the one
//!   token response. ~600 ms latency. Today's behaviour.
//! - `Classifier`: TF-IDF + LR (or embedding+KNN) classifier loaded from
//!   `picker_weights.json`. <50 ms.
//! - `Hybrid`: classifier first; if confidence is below
//!   `confidence_threshold`, fall back to the LLM call. Combines the
//!   classifier's speed on common phrasings with the LLM's robustness on
//!   novel ones.
//!
//! The picker prompt sees only `{id, description}` pairs — no tool
//! schemas, no parameter lists, no per-skill prompt fragments.

use std::collections::HashSet;
use std::path::PathBuf;

use radiobox_voice::ollama;
use radiobox_voice::skill::{Skill, Utterance};
use radiobox_voice::VoiceConfig;
use tracing::{info, warn};

use super::classifier::Classifier;
use super::OrchestratorContext;

/// Which picker mechanism the router should use. Configured per host via
/// `RADIOBOX_SKILL_PICKER_KIND`; the matrix harness overrides it per arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    /// LLM call to `gemma4:e4b`, one-token output. ~600 ms.
    Llm,
    /// Classifier inference only (TF-IDF + LR or embedding+KNN).
    /// Sub-threshold confidence is reported as an invalid response so the
    /// router falls through to the aggregator.
    Classifier,
    /// Classifier first; on low confidence, fall back to the LLM call.
    Hybrid,
}

impl PickerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PickerKind::Llm => "llm",
            PickerKind::Classifier => "classifier",
            PickerKind::Hybrid => "hybrid",
        }
    }
}

/// Which mechanism actually produced the pick on a given turn. Reported
/// to the activations row's `picker_kind` field for post-hoc analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerMechanism {
    Llm,
    Classifier,
    ClassifierFallbackLlm,
}

impl PickerMechanism {
    pub fn as_str(self) -> &'static str {
        match self {
            PickerMechanism::Llm => "llm",
            PickerMechanism::Classifier => "classifier",
            PickerMechanism::ClassifierFallbackLlm => "classifier_fallback_llm",
        }
    }
}

/// Configuration for the picker subcomponent. Carries the bits that used
/// to live as explicit args to `SkillPickerRouter::new` plus the §3
/// classifier knobs.
pub struct PickerConfig {
    pub fallthrough_id: &'static str,
    pub voice_config: VoiceConfig,
    pub kind: PickerKind,
    /// Path to the classifier weights JSON. Required when
    /// `kind != PickerKind::Llm`. When `None` and the kind is non-LLM,
    /// the picker falls back to `Llm` behaviour with a warning at boot.
    pub classifier_weights_path: Option<PathBuf>,
    /// Threshold for the classifier's top prediction. Used by
    /// `Classifier` (sub-threshold → invalid) and `Hybrid` (sub-threshold
    /// → fall back to LLM). Defaults to 0.7.
    pub confidence_threshold: f32,
}

impl PickerConfig {
    /// Defaults suitable for the LLM-picker behaviour (Slice 3.6).
    /// `kind` is `Llm`; no classifier knobs are read.
    pub fn llm(fallthrough_id: &'static str) -> Self {
        Self {
            fallthrough_id,
            // In-turn call — bounded by the intent deadline, like the
            // aggregator and scoped call sites (voice-turn-mixup #03).
            voice_config: VoiceConfig::for_intent(),
            kind: PickerKind::Llm,
            classifier_weights_path: None,
            confidence_threshold: 0.7,
        }
    }
}

/// The skill-picker decision for a single turn.
#[derive(Debug, Clone)]
pub enum PickerOutcome {
    /// The picker emitted a valid id from the offered set.
    Picked {
        id: String,
        mechanism: PickerMechanism,
    },
    /// The picker emitted a token outside the offered set, the LLM call
    /// failed, or the classifier returned sub-threshold confidence in
    /// `Classifier` mode. The caller falls through to the aggregator.
    InvalidResponse {
        /// What the model actually emitted (truncated). Logged for
        /// diagnostics — never used as a skill id.
        raw: String,
    },
}

pub(super) struct Picker {
    /// Pre-rendered system prompt listing every claiming skill's id +
    /// description plus the aggregator fallthrough id. Built once at
    /// router construction.
    system_prompt: String,
    /// The set of valid ids the picker is allowed to return.
    valid_ids: HashSet<String>,
    /// Voice config for the LLM-mechanism path.
    voice_config: VoiceConfig,
    /// Which mechanism to use this turn.
    kind: PickerKind,
    /// Optional classifier — populated when `kind != Llm` and the weights
    /// file was loaded successfully. If construction failed, the picker
    /// degrades to LLM-only behaviour (`kind` is rewritten to `Llm` at
    /// boot).
    classifier: Option<Classifier>,
    /// Threshold for the classifier's top prediction.
    confidence_threshold: f32,
}

impl Picker {
    /// Build a picker from the advertised skill set.
    ///
    /// `scoped_skills` must NOT include skills whose `dispatch` falls
    /// back to their regex-only `try_dispatch` (i.e. unmigrated skills).
    /// Per the `skill-routing` capability ("Picker-advertised set
    /// contains only skills with their own scoped dispatch"), the
    /// post-S3.6 advertised set is `[weather, bbc, timer, shopping_list]`
    /// — each ships its own scoped LLM call.
    pub(super) fn new(
        scoped_skills: &[Box<dyn Skill<OrchestratorContext>>],
        cfg: PickerConfig,
    ) -> Self {
        let refs: Vec<&dyn Skill<OrchestratorContext>> =
            scoped_skills.iter().map(|s| s.as_ref()).collect();
        Self::from_refs(&refs, cfg)
    }

    /// Reference-based constructor used by `SkillRouter::with_picker_from_registry`,
    /// so the picker can be built from the registry's already-owned skills
    /// without a separate fresh `Box::new(WeatherSkill::new())` pass.
    pub(super) fn from_refs(
        scoped_skills: &[&dyn Skill<OrchestratorContext>],
        cfg: PickerConfig,
    ) -> Self {
        let mut lines = String::new();
        lines.push_str(
            "Decide which handler should take the user's utterance. Reply with one of these \
             ids and nothing else — no punctuation, no explanation, no quotes.\n\n",
        );
        let mut valid_ids: HashSet<String> = HashSet::new();
        for skill in scoped_skills {
            lines.push_str("- ");
            lines.push_str(skill.id());
            lines.push_str(" — ");
            lines.push_str(skill.description());
            lines.push('\n');
            valid_ids.insert(skill.id().to_string());
        }
        lines.push_str("- ");
        lines.push_str(cfg.fallthrough_id);
        lines.push_str(" — anything that doesn't fit the above: playback control (pause / resume / stop / louder / quieter / next / previous), now-playing queries, stop-everything, or any utterance whose intent is unclear\n");
        valid_ids.insert(cfg.fallthrough_id.to_string());

        // Load the classifier if needed. On load failure, degrade to LLM.
        let (classifier, effective_kind) = match cfg.kind {
            PickerKind::Llm => (None, PickerKind::Llm),
            PickerKind::Classifier | PickerKind::Hybrid => {
                match cfg.classifier_weights_path.as_ref() {
                    Some(path) => match Classifier::load_from_path(path) {
                        Ok(c) => (Some(c), cfg.kind),
                        Err(err) => {
                            warn!(
                                error = %err,
                                path = %path.display(),
                                "[picker] failed to load classifier weights; degrading to LLM picker"
                            );
                            (None, PickerKind::Llm)
                        }
                    },
                    None => {
                        warn!(
                            "[picker] kind={} but classifier_weights_path is None; \
                             degrading to LLM picker",
                            cfg.kind.as_str()
                        );
                        (None, PickerKind::Llm)
                    }
                }
            }
        };

        Self {
            system_prompt: lines,
            valid_ids,
            voice_config: cfg.voice_config,
            kind: effective_kind,
            classifier,
            confidence_threshold: cfg.confidence_threshold,
        }
    }

    /// The pre-rendered picker system prompt. Exposed for tests/diagnostics.
    #[cfg(test)]
    pub(super) fn system_prompt(&self) -> &str {
        &self.system_prompt
    }

    /// The set of ids the picker is allowed to return.
    #[cfg(test)]
    pub(super) fn valid_ids(&self) -> &HashSet<String> {
        &self.valid_ids
    }

    pub(super) fn kind(&self) -> PickerKind {
        self.kind
    }

    /// Dispatch the picker per the configured mechanism. MUST NOT panic
    /// — any failure is a "fall through to the aggregator" signal.
    pub(super) async fn pick(&self, utt: &Utterance) -> PickerOutcome {
        let user = utt.text.trim();
        if user.is_empty() {
            return PickerOutcome::InvalidResponse { raw: String::new() };
        }

        match self.kind {
            PickerKind::Llm => self.pick_llm(user).await,
            PickerKind::Classifier => self.pick_classifier_only(user),
            PickerKind::Hybrid => self.pick_hybrid(user).await,
        }
    }

    async fn pick_llm(&self, user: &str) -> PickerOutcome {
        self.pick_llm_with_mechanism(user, PickerMechanism::Llm)
            .await
    }

    /// LLM picker call. `mechanism` is the value reported on a successful
    /// pick — `Llm` for kind=Llm, `ClassifierFallbackLlm` for the hybrid
    /// fallback path.
    async fn pick_llm_with_mechanism(
        &self,
        user: &str,
        mechanism: PickerMechanism,
    ) -> PickerOutcome {
        let raw = match ollama::pick_skill(&self.system_prompt, user, &self.voice_config).await {
            Ok(s) => s,
            Err(err) => {
                warn!(
                    error = %err,
                    "[router] skill-picker LLM call failed; falling through to aggregator"
                );
                return PickerOutcome::InvalidResponse { raw: String::new() };
            }
        };

        let cleaned = clean_picker_response(&raw);
        if self.valid_ids.contains(&cleaned) {
            info!(picker_pick = %cleaned, mechanism = mechanism.as_str(), "[router] picker chose skill");
            PickerOutcome::Picked {
                id: cleaned,
                mechanism,
            }
        } else {
            warn!(
                raw = %raw,
                cleaned = %cleaned,
                "[router] picker emitted token outside valid id set; falling through"
            );
            PickerOutcome::InvalidResponse { raw }
        }
    }

    fn pick_classifier_only(&self, user: &str) -> PickerOutcome {
        let Some(classifier) = &self.classifier else {
            // Degraded at boot — should have been rewritten to Llm. Safety
            // net: treat as invalid so we fall through.
            return PickerOutcome::InvalidResponse { raw: String::new() };
        };
        let (id, confidence) = classifier.predict(user);
        if !self.valid_ids.contains(&id) {
            warn!(
                predicted = %id,
                "[router] classifier emitted id not in advertised set; falling through"
            );
            return PickerOutcome::InvalidResponse { raw: id };
        }
        if confidence < self.confidence_threshold {
            info!(
                predicted = %id,
                confidence,
                threshold = self.confidence_threshold,
                "[router] classifier confidence below threshold; falling through"
            );
            return PickerOutcome::InvalidResponse { raw: id };
        }
        info!(
            picker_pick = %id,
            confidence,
            mechanism = "classifier",
            "[router] classifier chose skill"
        );
        PickerOutcome::Picked {
            id,
            mechanism: PickerMechanism::Classifier,
        }
    }

    async fn pick_hybrid(&self, user: &str) -> PickerOutcome {
        let Some(classifier) = &self.classifier else {
            // Degraded at boot — should have been rewritten to Llm.
            return self.pick_llm(user).await;
        };
        let (id, confidence) = classifier.predict(user);
        if self.valid_ids.contains(&id) && confidence >= self.confidence_threshold {
            info!(
                picker_pick = %id,
                confidence,
                mechanism = "classifier",
                "[router] hybrid: classifier confident, using its pick"
            );
            return PickerOutcome::Picked {
                id,
                mechanism: PickerMechanism::Classifier,
            };
        }
        info!(
            predicted = %id,
            confidence,
            threshold = self.confidence_threshold,
            "[router] hybrid: classifier sub-threshold, falling back to LLM"
        );
        self.pick_llm_with_mechanism(user, PickerMechanism::ClassifierFallbackLlm)
            .await
    }
}

/// Normalise the picker's raw output: lowercase, trim whitespace, strip
/// trailing punctuation, take only the first whitespace-separated word.
fn clean_picker_response(raw: &str) -> String {
    let trimmed = raw.trim();
    let first = trimmed.split_whitespace().next().unwrap_or("");
    first
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '_')
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use radiobox_voice::skill::{SkillFailure, SkillManifest, SkillOutcome};

    static STUB_MANIFEST: SkillManifest = SkillManifest {
        claims_via_regex: false,
        picker_advertised: true,
        aggregator_order: Some(0),
        before: &[],
    };

    struct StubSkill {
        id: &'static str,
        description: &'static str,
    }

    #[async_trait]
    impl Skill<OrchestratorContext> for StubSkill {
        fn id(&self) -> &'static str {
            self.id
        }
        fn manifest(&self) -> &'static SkillManifest {
            &STUB_MANIFEST
        }
        fn description(&self) -> &'static str {
            self.description
        }
        async fn try_dispatch(
            &self,
            _ctx: &OrchestratorContext,
            _utt: &Utterance,
        ) -> Option<Result<SkillOutcome, SkillFailure>> {
            None
        }
    }

    fn build_picker() -> Picker {
        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
            Box::new(StubSkill {
                id: "weather",
                description: "weather forecasts for a place",
            }),
            Box::new(StubSkill {
                id: "bbc",
                description: "play BBC live stations or programmes",
            }),
        ];
        Picker::new(&skills, PickerConfig::llm("llm_fallthrough"))
    }

    #[test]
    fn prompt_contains_id_and_description_for_each_skill() {
        let p = build_picker();
        let prompt = p.system_prompt();
        assert!(prompt.contains("- weather — weather forecasts for a place"));
        assert!(prompt.contains("- bbc — play BBC live stations or programmes"));
        assert!(prompt.contains("- llm_fallthrough — anything that doesn't fit"));
    }

    /// Per the `skill-routing` capability ("Picker-advertised set
    /// contains only skills with their own scoped dispatch"), a skill in
    /// the advertised set must override `description()` to a string that
    /// is distinct from its `id()`. The default `description()` returns
    /// `id()`, so a non-overridden default signals an author who forgot
    /// to wire the scoped path.
    #[test]
    fn picker_advertised_set_matches_scoped_dispatch_signature() {
        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
            Box::new(StubSkill {
                id: "weather",
                description: "weather forecasts for a place",
            }),
            Box::new(StubSkill {
                id: "bbc",
                description: "play BBC live stations or programmes",
            }),
        ];
        for skill in &skills {
            assert_ne!(
                skill.description(),
                skill.id(),
                "picker-advertised skill `{}` must override description() (scoped-dispatch proxy)",
                skill.id()
            );
        }
    }

    #[test]
    fn prompt_excludes_tool_schemas() {
        let p = build_picker();
        let prompt = p.system_prompt();
        assert!(!prompt.contains("\"type\""));
        assert!(!prompt.contains("\"parameters\""));
        assert!(!prompt.contains("weather_query"));
        assert!(!prompt.contains("play_live_radio"));
    }

    #[test]
    fn valid_ids_includes_skills_and_fallthrough() {
        let p = build_picker();
        let ids = p.valid_ids();
        assert!(ids.contains("weather"));
        assert!(ids.contains("bbc"));
        assert!(ids.contains("llm_fallthrough"));
    }

    #[test]
    fn clean_picker_response_strips_punctuation_and_lowercases() {
        assert_eq!(clean_picker_response("weather"), "weather");
        assert_eq!(clean_picker_response("Weather."), "weather");
        assert_eq!(clean_picker_response("  weather\n"), "weather");
        assert_eq!(clean_picker_response("`weather`"), "weather");
        assert_eq!(clean_picker_response("weather is best"), "weather");
        assert_eq!(clean_picker_response(""), "");
        assert_eq!(clean_picker_response("llm_fallthrough"), "llm_fallthrough");
    }

    #[test]
    fn llm_kind_skips_classifier_load() {
        // `llm` kind shouldn't try to load classifier weights even if a
        // path is set (defensive; the env handling normally clears it).
        let p = build_picker();
        assert_eq!(p.kind, PickerKind::Llm);
    }

    #[test]
    fn non_llm_kind_without_weights_degrades_to_llm() {
        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(StubSkill {
            id: "weather",
            description: "weather forecasts",
        })];
        let cfg = PickerConfig {
            fallthrough_id: "llm_fallthrough",
            voice_config: VoiceConfig::default(),
            kind: PickerKind::Hybrid,
            classifier_weights_path: None,
            confidence_threshold: 0.7,
        };
        let p = Picker::new(&skills, cfg);
        assert_eq!(
            p.kind,
            PickerKind::Llm,
            "missing weights file must degrade to LLM"
        );
    }

    #[test]
    fn picker_prompt_includes_maths_description() {
        let skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![Box::new(StubSkill {
            id: "maths",
            description: "quick arithmetic and unit conversions (calculate, convert)",
        })];
        let p = Picker::new(&skills, PickerConfig::llm("llm_fallthrough"));
        let prompt = p.system_prompt();
        assert!(
            prompt.contains("maths"),
            "picker prompt must include 'maths' id"
        );
        assert!(
            prompt.contains("arithmetic and unit conversions"),
            "picker prompt must include maths description text"
        );
    }
}
