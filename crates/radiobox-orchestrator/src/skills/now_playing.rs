//! NowPlayingSkill — "what's playing", "what's on" and a few common
//! variants. Owns its dispatch: queries the resolver's playback-state,
//! merges with `ServerState.last_playback`, and returns the snapshot.

use std::sync::LazyLock;

use async_trait::async_trait;
use radiobox_common::skill_prompts::{now_playing_tools, NOW_PLAYING_PROMPT_FRAGMENT};
use radiobox_voice::skill::{
    IntentVia, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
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

/// Registered before SpotifySkill so "what's playing on spotify" routes
/// to NowPlaying's provider-aware branch rather than being stolen by
/// SpotifySkill's `\bspotify\b` keyword claim (UTM 2026-05-15 regression).
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_order: Some(2),
    before: &["spotify"],
};

#[async_trait]
impl Skill<OrchestratorContext> for NowPlayingSkill {
    fn id(&self) -> &'static str {
        "now-playing"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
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
    let provider = ctx.state.playback.current_provider().await;
    if provider == Provider::Spotify {
        return dispatch_spotify_now_playing(ctx, resolved, via).await;
    }

    let envelope: Value = resolve::playback_state(ctx.state.config.as_ref())
        .await
        .map_err(|err| map_resolver_error_for_skill("now_playing", err.to_string()))?;

    let mut current = ctx.state.playback.now_playing().await;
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
        reply_text: Some(confirmation),
        via,
        tool: Some("now_playing".to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        attributed_skill: Some("now-playing"),
        follow_up: None,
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
            reply_text: Some("Nothing is playing.".to_string()),
            via,
            tool: Some("now_playing".to_string()),
            result,
            confirmation: None,
            activation_args: super::shared::activation_args_for(resolved),
            attributed_skill: Some("now-playing"),
            follow_up: None,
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
                reply_text: Some("Nothing is playing.".to_string()),
                via,
                tool: Some("now_playing".to_string()),
                result,
                confirmation: None,
                activation_args: super::shared::activation_args_for(resolved),
                attributed_skill: Some("now-playing"),
                follow_up: None,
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

    let mut reply_text = None;
    if !should_suppress_spotify_tts(&result) {
        let confirmation = now_playing_confirmation_text(&result);
        let tts = dispatch_confirmation(&ctx.state, &confirmation).await;
        if let Some(tts) = tts {
            let diag = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
            result["tts"] = diag;
        }
        reply_text = Some(confirmation);
    }

    Ok(SkillOutcome {
        reply_text,
        via,
        tool: Some("now_playing".to_string()),
        result,
        confirmation: None,
        activation_args: super::shared::activation_args_for(resolved),
        attributed_skill: Some("now-playing"),
        follow_up: None,
    })
}

async fn attach_idle_confirmation(ctx: &OrchestratorContext, result: &mut Value) {
    let tts = dispatch_confirmation(&ctx.state, "Nothing is playing.").await;
    if let Some(t) = tts {
        let diag = serde_json::to_value(t).expect("TTS diagnostic should serialize");
        result["tts"] = diag;
    }
}

/// True when the now_playing envelope describes Spotify actively
/// playing — in which case TTS confirmation must be suppressed. On
/// UTM, librespot holds ALSA `default` exclusively, so a piper call
/// against the same device fails with `aplay: Device or resource
/// busy` (observed 2026-05-15). Even on the Pi (where dmix lets
/// piper share the sink), the song itself is the answer to "what's
/// playing" — speaking over it is poor UX. See
/// `.scratch/spotify-tts-alsa-collision-on-utm/`.
///
/// Only fires on the Spotify branch: this is called from
/// `dispatch_spotify_now_playing` so `source == "spotify"` is already
/// known. The `state == "playing"` check is the discriminator.
fn should_suppress_spotify_tts(result: &Value) -> bool {
    result.get("state").and_then(Value::as_str) == Some("playing")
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
    fn suppress_tts_when_spotify_is_playing() {
        let playing = serde_json::json!({
            "state": "playing",
            "source": "spotify",
            "title": "Loaded",
        });
        assert!(should_suppress_spotify_tts(&playing));
    }

    #[test]
    fn speak_tts_when_spotify_is_idle() {
        let idle = serde_json::json!({
            "state": "idle",
            "source": "spotify",
        });
        assert!(!should_suppress_spotify_tts(&idle));
    }

    #[test]
    fn speak_tts_when_state_field_is_missing() {
        let no_state = serde_json::json!({ "source": "spotify" });
        assert!(!should_suppress_spotify_tts(&no_state));
    }
}
