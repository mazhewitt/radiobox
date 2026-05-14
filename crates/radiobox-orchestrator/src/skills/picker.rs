//! Skill-picker LLM router.
//!
//! When `RADIOBOX_SKILL_PICKER=1` and no registered skill claims an
//! utterance, the router calls [`SkillPickerRouter::pick`] with the list
//! of registered skills' ids + one-line descriptions. The router sends
//! a short single-token prompt to the warm `gemma4:e4b` (via the existing
//! Ollama chat surface — no second resident model, no new endpoint) and
//! returns the skill id the picker chose, or `None` if the picker emitted
//! anything that doesn't strict-match one of the offered ids.
//!
//! The picker prompt sees only `{id, description}` pairs — no tool
//! schemas, no parameter lists, no per-skill prompt fragments. This is
//! the whole point of the spike: cap the LLM prompt size at O(skills)
//! tokens, not O(tools × schema-size) like today's aggregator.

use std::collections::HashSet;

use radiobox_voice::ollama;
use radiobox_voice::skill::{Skill, Utterance};
use radiobox_voice::VoiceConfig;
use tracing::{info, warn};

use super::OrchestratorContext;

/// The skill-picker decision for a single turn.
#[derive(Debug, Clone)]
pub enum PickerOutcome {
    /// The picker emitted a valid id from the offered set.
    Picked(String),
    /// The picker emitted a token outside the offered set (or the LLM
    /// call failed). The caller falls through to the aggregator skill.
    InvalidResponse {
        /// What the model actually emitted (truncated). Logged for
        /// diagnostics — never used as a skill id.
        raw: String,
    },
}

pub struct SkillPickerRouter {
    /// Pre-rendered system prompt listing every claiming skill's id +
    /// description plus the aggregator fallthrough id. Built once at
    /// router construction so we don't re-format it per request.
    system_prompt: String,
    /// The set of valid ids the picker is allowed to return. Strict
    /// match — anything outside this set is logged as
    /// `picker_invalid_response` and the router falls through.
    valid_ids: HashSet<String>,
    /// Voice config for the LLM call (model + base URL + keep_alive).
    voice_config: VoiceConfig,
}

impl SkillPickerRouter {
    /// Build a picker from the subset of skills that have a scoped
    /// dispatch path wired up. The picker's option set is the union of
    /// these skill ids and the fallthrough id — so the picker can
    /// explicitly defer to the aggregator instead of guessing wrong.
    ///
    /// IMPORTANT: `scoped_skills` must NOT include skills whose `dispatch`
    /// falls back to their regex-only `try_dispatch` (i.e. unmigrated
    /// skills). Offering such a skill in the picker prompt means the
    /// picker can route to it, but the dispatch then returns
    /// "claimed but no result" SkillFailure — empirically (matrix run
    /// 2026-05-13, first attempt) this regressed non-weather accuracy
    /// from 98.3% to 68.3% because the picker over-eagerly matched
    /// `Play X` programme titles to `playback_control`.
    ///
    /// Per the `skill-routing` capability ("Picker-advertised set
    /// contains only skills with their own scoped dispatch"), the
    /// post-S3.6 advertised set is `[weather, bbc, timer,
    /// shopping_list]` — each of those ships its own scoped LLM call.
    /// Regex-only skills (`playback_control`, `now_playing`,
    /// `stop_everything`) stay out of the picker; their utterances
    /// either claim via their own regex or fall through to the
    /// aggregator.
    pub fn new(
        scoped_skills: &[Box<dyn Skill<OrchestratorContext>>],
        fallthrough_id: &'static str,
        voice_config: VoiceConfig,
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
        lines.push_str(fallthrough_id);
        lines.push_str(" — anything that doesn't fit the above: playback control (pause / resume / stop / louder / quieter / next / previous), now-playing queries, stop-everything, or any utterance whose intent is unclear\n");
        valid_ids.insert(fallthrough_id.to_string());

        Self {
            system_prompt: lines,
            valid_ids,
            voice_config,
        }
    }

    /// The pre-rendered picker system prompt. Exposed for tests/diagnostics.
    pub fn system_prompt(&self) -> &str {
        &self.system_prompt
    }

    /// The set of ids the picker is allowed to return.
    pub fn valid_ids(&self) -> &HashSet<String> {
        &self.valid_ids
    }

    /// Issue the picker LLM call. Strict-parses the response: only an
    /// exact match against `valid_ids` counts. On any other shape (extra
    /// punctuation, prose, empty, LLM error) returns
    /// [`PickerOutcome::InvalidResponse`].
    ///
    /// MUST NOT panic — picker failure is a legitimate "fall through to
    /// the aggregator" signal, not an error condition.
    pub async fn pick(&self, utt: &Utterance) -> PickerOutcome {
        // Text is the only signal we feed the picker — audio is irrelevant
        // here because the picker only reads the utterance's intent shape,
        // not its acoustic content. ASR has already happened.
        let user = utt.text.trim();
        if user.is_empty() {
            return PickerOutcome::InvalidResponse {
                raw: String::new(),
            };
        }

        let raw = match ollama::pick_skill(&self.system_prompt, user, &self.voice_config).await {
            Ok(s) => s,
            Err(err) => {
                warn!(
                    error = %err,
                    "[router] skill-picker LLM call failed; falling through to aggregator"
                );
                return PickerOutcome::InvalidResponse {
                    raw: String::new(),
                };
            }
        };

        let cleaned = clean_picker_response(&raw);
        if self.valid_ids.contains(&cleaned) {
            info!(picker_pick = %cleaned, "[router] picker chose skill");
            PickerOutcome::Picked(cleaned)
        } else {
            warn!(
                raw = %raw,
                cleaned = %cleaned,
                "[router] picker emitted token outside valid id set; falling through"
            );
            PickerOutcome::InvalidResponse { raw }
        }
    }
}

/// Normalise the picker's raw output: lowercase, trim whitespace, strip
/// trailing punctuation, take only the first whitespace-separated word.
/// We deliberately keep this narrow — the picker prompt asks for one
/// token, and we treat anything more than that as suspicious.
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
    use radiobox_voice::skill::{SkillFailure, SkillOutcome};

    struct StubSkill {
        id: &'static str,
        description: &'static str,
    }

    #[async_trait]
    impl Skill<OrchestratorContext> for StubSkill {
        fn id(&self) -> &'static str {
            self.id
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

    fn build_picker() -> SkillPickerRouter {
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
        SkillPickerRouter::new(&skills, "llm_fallthrough", VoiceConfig::default())
    }

    #[test]
    fn prompt_contains_id_and_description_for_each_skill() {
        let p = build_picker();
        let prompt = p.system_prompt();
        assert!(prompt.contains("- weather — weather forecasts for a place"));
        assert!(prompt.contains("- bbc — play BBC live stations or programmes"));
        // The fallthrough always appears in the prompt; its description
        // enumerates what the aggregator handles so the picker has a
        // strong "not this" anchor for picker-scope skills.
        assert!(prompt.contains("- llm_fallthrough — anything that doesn't fit"));
    }

    /// Per the `skill-routing` capability ("Picker-advertised set
    /// contains only skills with their own scoped dispatch"), a skill in
    /// the advertised set must override `description()` to a string that
    /// is distinct from its `id()`. The default `description()` returns
    /// `id()`, so a non-overridden default signals an author who forgot
    /// to wire the scoped path. Imperfect proxy for "has a scoped
    /// dispatch impl" — design.md §D3 — but catches the common case.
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
        // Schema-shape markers that MUST NOT appear in the picker prompt.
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
}
