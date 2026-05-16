//! NowPlayingSkill — "what's playing", "what's on" and a few common
//! variants. Owns its dispatch: queries the resolver's playback-state,
//! merges with `ServerState.last_playback`, and returns the snapshot.

use std::sync::LazyLock;

use async_trait::async_trait;
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use radiobox_common::skill_prompts::{now_playing_tools, NOW_PLAYING_PROMPT_FRAGMENT};
use regex::Regex;
use serde_json::Value;

use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::http::map_resolver_error_for_skill;
use crate::resolve;
use crate::spotify::{NowPlaying as SpotifyNowPlaying, Provider};

static NOW_PLAYING_RE: LazyLock<Regex> = LazyLock::new(|| {
    // Note the trailing `(?:\s+on\s+\S.+)?` — accepts "what's playing
    // on spotify", "what's playing on the radio", etc. Without this,
    // the Spotify keyword claim would steal "what's playing on
    // spotify" and try to dispatch it as a `play_spotify` request
    // (UTM 2026-05-15: empty-query validation error). The trailing
    // suffix matches anything; now_playing's provider-aware branch
    // already routes to the right backend.
    Regex::new(
        r"(?i)^(?:what(?:'s| is) (?:playing|on)(?: now| right now)?|what am i listening to|now playing)(?:\s+on\s+\S.+)?$",
    )
    .unwrap()
});

pub struct NowPlayingSkill;

impl NowPlayingSkill {
    pub fn new() -> Self {
        Self
    }

    fn match_regex(utt: &Utterance) -> Option<ResolvedCommand> {
        let text = utt.text.trim();
        if !NOW_PLAYING_RE.is_match(text) {
            return None;
        }
        Some(ResolvedCommand {
            playable: ResolvedPlayable::NowPlaying,
            heard_text: text.to_string(),
        })
    }
}

impl Default for NowPlayingSkill {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Skill<OrchestratorContext> for NowPlayingSkill {
    fn id(&self) -> &'static str {
        "now-playing"
    }

    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        let resolved = Self::match_regex(utt)?;
        Some(dispatch_now_playing(ctx, &resolved, IntentVia::Regex).await)
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(NOW_PLAYING_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        now_playing_tools()
    }
}

/// Dispatch a pre-resolved now-playing command. Exposed so `BbcSkill` can
/// call it when the LLM returns `now_playing` from open-vocab audio.
pub(crate) async fn dispatch_now_playing(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    // Provider-aware branch (per add-spotify-playback design D6).
    // The BBC path keeps today's resolver-`/state` mapping; the Spotify
    // path queries the Web API. The branch is read-only — no provider
    // switch happens here.
    let provider = *ctx.state.current_provider.read().await;
    if provider == Provider::Spotify {
        return dispatch_spotify_now_playing(ctx, resolved, via).await;
    }

    let envelope: Value = resolve::playback_state(ctx.state.config.as_ref())
        .await
        .map_err(|err| map_resolver_error_for_skill("now_playing", err.to_string()))?;

    let mut current = ctx.state.last_playback.read().await.clone();
    if let Some(s) = envelope.get("state").and_then(Value::as_str) {
        current.state = s.to_string();
    }
    if let Some(t) = envelope.get("title").and_then(Value::as_str) {
        current.title = Some(t.to_string());
    }
    if let Some(src) = envelope.get("source").and_then(Value::as_str) {
        current.source = Some(src.to_string());
    }
    if let Some(tier) = envelope.get("tier").and_then(Value::as_str) {
        current.tier = Some(tier.to_string());
    }
    current.media_time = envelope.get("position_s").and_then(Value::as_f64);
    current.duration = envelope.get("duration_s").and_then(Value::as_f64);

    let mut result =
        serde_json::to_value(current.clone()).expect("now playing state should serialize");

    let confirmation = now_playing_confirmation_text(&result);
    let tts = dispatch_confirmation(&ctx.state, &confirmation).await;
    if let Some(tts) = tts {
        let diag = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
        result["tts"] = diag;
    }

    Ok(SkillOutcome {
        via,
        tool: Some("now_playing".to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        should_unpause_after: true,
        attributed_skill: Some("now-playing"),
    })
}

/// Spotify branch — query `/v1/me/player/currently-playing`, map to the
/// same envelope shape now_playing uses for BBC (state / title /
/// position_s / duration_s / source) with `source = "spotify"`.
/// `Idle` (HTTP 204 from Spotify or no `item`) → `state = "idle"` and
/// no title.
async fn dispatch_spotify_now_playing(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    if let Some(reason) = ctx.state.spotify_client.is_degraded().await {
        // now_playing on a degraded Spotify client: report idle rather
        // than spoken error — asking "what's playing" should never
        // produce an auth error. (D7 explicitly speaks for play/
        // playback_control; nothing for now_playing.)
        tracing::warn!(target: "spotify", reason, "now_playing fell back to idle (degraded)");
        let mut result = serde_json::json!({
            "state": "idle",
            "source": "spotify",
        });
        attach_idle_confirmation(ctx, &mut result).await;
        return Ok(SkillOutcome {
            via,
            tool: Some("now_playing".to_string()),
            result,
            confirmation: None,
            activation_args: super::shared::activation_args_for(resolved),
            should_unpause_after: true,
            attributed_skill: Some("now-playing"),
        });
    }
    let now = match ctx.state.spotify_client.currently_playing().await {
        Ok(n) => n,
        Err(err) => {
            // Spotify API blip — report idle but log. now_playing is a
            // diagnostic verb; failing it with a hard error is worse UX
            // than reporting idle and letting the user retry.
            tracing::warn!(target: "spotify", error = %err, "now_playing spotify call failed; reporting idle");
            let mut result = serde_json::json!({
                "state": "idle",
                "source": "spotify",
            });
            attach_idle_confirmation(ctx, &mut result).await;
            return Ok(SkillOutcome {
                via,
                tool: Some("now_playing".to_string()),
                result,
                confirmation: None,
                activation_args: super::shared::activation_args_for(resolved),
                should_unpause_after: true,
                attributed_skill: Some("now-playing"),
            });
        }
    };

    let mut result = match now {
        SpotifyNowPlaying::Idle => serde_json::json!({
            "state": "idle",
            "source": "spotify",
        }),
        SpotifyNowPlaying::Playing {
            title,
            artist,
            position_ms,
            duration_ms,
        } => {
            let mut v = serde_json::json!({
                "state": "playing",
                "title": title,
                "source": "spotify",
                "position_s": (position_ms as f64) / 1000.0,
            });
            if let Some(a) = artist {
                v["artist"] = Value::String(a);
            }
            if let Some(d_ms) = duration_ms {
                v["duration_s"] = serde_json::json!((d_ms as f64) / 1000.0);
            }
            v
        }
    };

    if should_speak_now_playing(&result) {
        let confirmation = now_playing_confirmation_text(&result);
        let tts = dispatch_confirmation(&ctx.state, &confirmation).await;
        if let Some(tts) = tts {
            let diag = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
            result["tts"] = diag;
        }
    }

    Ok(SkillOutcome {
        via,
        tool: Some("now_playing".to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        should_unpause_after: true,
        attributed_skill: Some("now-playing"),
    })
}

async fn attach_idle_confirmation(ctx: &OrchestratorContext, result: &mut Value) {
    let tts = dispatch_confirmation(&ctx.state, "Nothing is playing.").await;
    if let Some(t) = tts {
        let diag = serde_json::to_value(t).expect("TTS diagnostic should serialize");
        result["tts"] = diag;
    }
}

fn should_speak_now_playing(result: &Value) -> bool {
    result.get("state").and_then(Value::as_str) != Some("playing")
}

fn now_playing_confirmation_text(result: &Value) -> String {
    if let Some(title) = result
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty())
    {
        return format!("Now playing {title}");
    }
    if let Some(state) = result
        .get("state")
        .and_then(Value::as_str)
        .filter(|state| !state.is_empty())
    {
        return format!("Playback is {state}");
    }
    "Here is the current playback state".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(text: &str) -> bool {
        NowPlayingSkill::match_regex(&Utterance::text(text)).is_some()
    }

    #[test]
    fn recognised_phrases() {
        assert!(matches("what's playing"));
        assert!(matches("what is playing"));
        assert!(matches("what's on"));
        assert!(matches("what's playing now"));
        assert!(matches("what am I listening to"));
        assert!(matches("now playing"));
        // Trailing "on X" — added 2026-05-15 so the Spotify keyword
        // claim doesn't steal "what's playing on spotify" as a
        // play_spotify call.
        assert!(matches("what's playing on spotify"));
        assert!(matches("what's playing on the radio"));
        assert!(matches("what is playing on radio 4"));
    }

    #[test]
    fn rejects_unrelated() {
        assert!(!matches("play radio 4"));
        assert!(!matches("pause"));
        assert!(!matches("stop everything"));
        assert!(!matches("set a five minute timer"));
        // "play X" must not match via the "on X" relaxation; ensure
        // the prefix is still anchored on "what's playing".
        assert!(!matches("play on spotify"));
    }

    #[test]
    fn skill_id_is_kebab_case() {
        assert_eq!(NowPlayingSkill::new().id(), "now-playing");
    }

    #[test]
    fn should_speak_now_playing_suppresses_playing_spotify() {
        let result = serde_json::json!({
            "state": "playing",
            "source": "spotify",
            "title": "Loaded",
            "artist": "Primal Scream"
        });
        assert!(!should_speak_now_playing(&result));
    }

    #[test]
    fn should_speak_now_playing_allows_idle_spotify() {
        let result = serde_json::json!({"state": "idle", "source": "spotify"});
        assert!(should_speak_now_playing(&result));
    }

    // The `SpotifyNowPlaying` enum currently produces only `state: "idle"` or
    // `state: "playing"` envelopes, so the predicate's call site never sees a
    // missing `state` field today. The next two tests document the predicate's
    // fail-safe default (speak rather than go silent) for hypothetical future
    // producers; they are not regression coverage of any current call path.
    #[test]
    fn should_speak_now_playing_defaults_true_when_state_missing() {
        assert!(should_speak_now_playing(&serde_json::json!({"source": "spotify"})));
        assert!(should_speak_now_playing(&serde_json::json!({})));
    }

    // The BBC branch (`dispatch_now_playing`) calls `dispatch_confirmation`
    // directly and does NOT invoke this predicate. This test documents the
    // predicate's source-agnostic contract for a possible future where the BBC
    // branch opts in to the same suppression policy — it is not regression
    // coverage of any current call path.
    #[test]
    fn should_speak_now_playing_suppresses_playing_bbc_shaped() {
        let result = serde_json::json!({
            "state": "playing",
            "source": "tier1",
            "title": "BBC Radio 4"
        });
        assert!(!should_speak_now_playing(&result));
    }
}
