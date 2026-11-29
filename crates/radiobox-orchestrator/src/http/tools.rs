use std::sync::Arc;

use axum::extract::{Path, State};
use axum::response::IntoResponse;
use axum::Json;
use radiobox_common::tool_schemas::{
    AddToShoppingListArgs, PlayAudioArgs, PlayLiveRadioArgs, PlaybackControlArgs,
};
use radiobox_common::types::ContentType;
use serde_json::Value;

use crate::server::ServerState;

use super::errors::{skill_failure_to_app_error, AppError};
use super::ok;
use super::shopping::execute_add_to_shopping_list;

/// The tools this orchestrator can actually run, and therefore exactly what
/// `GET /mcp/tools` advertises (see
/// `.scratch/archive/mcp-tool-handler-parity/01-non-bbc-tools-have-no-post-handler.md`,
/// option 2). `post_tool` rejects anything not in this list before it reaches
/// the dispatch match, so the list — not the match — is the gate; the parity
/// test in `tests/http_tool_schemas.rs` is the tripwire for a match arm added
/// without a list entry.
///
/// `now_playing` is handled by `GET /mcp/tools/now_playing`, not by
/// `post_tool`, but it is a runnable tool and so is advertised.
const HANDLED_TOOLS: &[&str] = &[
    "play_live_radio",
    "play_audio",
    "list_episodes",
    "playback_control",
    "now_playing",
    "add_to_shopping_list",
    "play_spotify",
    // Served from `mcp_only_tools`, never shipped to the voice model.
    "search_spotify",
];

/// Names of the tools with an MCP handler. Used by `get_tool_schemas` to
/// filter the shared schema union, and by the parity test.
pub fn handled_tool_names() -> &'static [&'static str] {
    HANDLED_TOOLS
}

pub(super) async fn post_tool(
    State(state): State<Arc<ServerState>>,
    Path(tool): Path<String>,
    payload: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<impl IntoResponse, AppError> {
    let body = payload
        .map_err(|err| AppError::validation(Some(tool.clone()), err.body_text()))?
        .0;

    // Single gate: a tool absent from HANDLED_TOOLS is unknown, whether or not
    // a match arm exists below.
    if !HANDLED_TOOLS.contains(&tool.as_str()) {
        return Err(AppError::Validation {
            tool: Some(tool.clone()),
            message: format!("unknown MCP tool: {tool}"),
        });
    }

    match tool.as_str() {
        "play_live_radio" => {
            let args: PlayLiveRadioArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            let result = crate::skills::bbc::execute_resolve_and_play(
                &state,
                "play_live_radio",
                ContentType::LiveRadio,
                &args.station,
                Some(args.heard_text),
                // The MCP surface has no dialogue window: never ask, play.
                false,
                // Live radio has no episode selector.
                None,
            )
            .await?
            .played_or_refuse("play_live_radio", &args.station)?;
            Ok(ok(Some("play_live_radio"), result))
        }
        "play_audio" => {
            let args: PlayAudioArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            let result = crate::skills::bbc::execute_resolve_and_play(
                &state,
                "play_audio",
                ContentType::Audio,
                &args.name,
                Some(args.heard_text),
                // The MCP surface has no dialogue window: never ask, play.
                false,
                // The `episode` argument is classified with the BBC
                // vocabulary (`Numerals::Reject`) exactly as the voice path
                // does, so the two surfaces select the same episode for the
                // same token.
                crate::skills::bbc::bbc_selector(args.episode.as_deref()),
            )
            .await?
            // The MCP tool surface is a request to PLAY something; it has no
            // spoken window and no way to carry a question back to a user. An
            // ambiguous resolution therefore refuses here rather than
            // blind-playing the shortlist's first entry — the behaviour this
            // change exists to remove does not get to survive in the one caller
            // that cannot ask. The voice path (`/listen` → `dispatch_audio`) is
            // where the confirmation actually happens.
            .played_or_refuse("play_audio", &args.name)?;
            Ok(ok(Some("play_audio"), result))
        }
        "list_episodes" => {
            #[derive(serde::Deserialize)]
            struct ListEpisodesArgs {
                name: String,
                #[serde(default)]
                #[allow(dead_code)]
                heard_text: String,
            }
            let args: ListEpisodesArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            // Never plays, never opens a window: the same selection the voice
            // path speaks, returned as data. A programme that cannot be listed
            // (Tier 3, or a listing the resolver could not supply) is the
            // `unknown_entity` 404 the spec specifies.
            let list =
                crate::skills::bbc::execute_list_episodes(&state, "list_episodes", &args.name)
                    .await?;
            Ok(ok(
                Some("list_episodes"),
                serde_json::json!({
                    "programme_id": list.programme_id,
                    "episodes": list
                        .episodes
                        .iter()
                        .map(|e| serde_json::json!({
                            "episode_pid": e.episode_pid,
                            "title": e.title,
                        }))
                        .collect::<Vec<_>>(),
                }),
            ))
        }
        "playback_control" => {
            let args: PlaybackControlArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            // ResumeProvider carries `target` (provider-named resume) and
            // needs the dedicated dispatch so the target reaches the core.
            if matches!(
                args.action,
                radiobox_common::tool_schemas::PlaybackControlRequestAction::ResumeProvider
            ) {
                let result =
                    crate::http::playback::dispatch_resume_provider_mcp(&state, args.target)
                        .await?;
                return Ok(ok(Some("playback_control"), result));
            }
            // SeekRelative carries `delta_s`; VolumeSet carries `level` — both
            // are sibling fields on the args. Plumb both through.
            let result = crate::http::playback::execute_playback_control_with_delta(
                &state,
                args.action,
                args.delta_s,
                args.level,
            )
            .await?;
            Ok(ok(Some("playback_control"), result))
        }
        "add_to_shopping_list" => {
            let args: AddToShoppingListArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            let result = execute_add_to_shopping_list(&state, &args.item).await?;
            Ok(ok(Some("add_to_shopping_list"), result))
        }
        "play_spotify" => {
            let (q, heard_text) = spotify_query(&tool, body)?;
            // Construct a fresh skill instance — cheap (two Arc clones)
            // and avoids exposing the skill_router's internal slot.
            let skill = crate::skills::SpotifySkill::new(
                state.spotify_client.clone(),
                state.playback.clone(),
            );
            let ctx = crate::skills::OrchestratorContext::new(state.clone());
            let outcome = skill
                .play_spotify_handler(&ctx, q, &heard_text)
                .await
                .map_err(skill_failure_to_app_error)?;
            Ok(ok(Some("play_spotify"), outcome.result))
        }
        "search_spotify" => {
            // play_spotify's search with nothing played: no skill, no
            // context, no device lookup, no provider state.
            let (q, _) = spotify_query(&tool, body)?;
            let rungs = state
                .spotify_client
                .search_shortlists(&q)
                .await
                .map_err(|err| search_error(&tool, err))?;
            Ok(ok(
                Some("search_spotify"),
                serde_json::json!({ "rungs": rungs }),
            ))
        }
        // Unreachable while every HANDLED_TOOLS entry has an arm above (the
        // gate before this match already rejected everything else). Kept as a
        // defensive backstop rather than `unreachable!()`: a list entry added
        // without an arm must answer with the same validation error, not
        // panic a request handler.
        other => Err(AppError::Validation {
            tool: Some(other.to_string()),
            message: format!("unknown MCP tool: {other}"),
        }),
    }
}

/// The `play_spotify` / `search_spotify` arguments as a `StructuredQuery`
/// plus `heard_text`; an empty query is a validation error.
fn spotify_query(
    tool: &str,
    body: Value,
) -> Result<(crate::spotify::StructuredQuery, String), AppError> {
    #[derive(serde::Deserialize)]
    struct SpotifyArgs {
        #[serde(default)]
        track: Option<String>,
        #[serde(default)]
        album: Option<String>,
        #[serde(default)]
        artist: Option<String>,
        #[serde(default)]
        playlist: Option<String>,
        #[serde(default)]
        show: Option<String>,
        #[serde(default)]
        genre: Option<String>,
        #[serde(default)]
        year: Option<String>,
        #[serde(default)]
        episode: Option<String>,
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        heard_text: String,
    }
    let args: SpotifyArgs = serde_json::from_value(body)
        .map_err(|err| AppError::validation(Some(tool.to_string()), err.to_string()))?;
    let q = crate::spotify::StructuredQuery {
        track: args.track,
        album: args.album,
        artist: args.artist,
        playlist: args.playlist,
        show: args.show,
        genre: args.genre,
        year: args.year,
        episode: args.episode,
        query: args.query,
    };
    if q.is_empty() {
        return Err(AppError::validation(
            Some(tool.to_string()),
            "query is empty",
        ));
    }
    Ok((q, args.heard_text))
}

/// A `search_spotify` failure as the envelope error `play_spotify` would
/// give for the same cause.
fn search_error(tool: &str, err: crate::spotify::SpotifyError) -> AppError {
    use crate::spotify::SpotifyError as E;
    let tool = Some(tool.to_string());
    let message = err.to_string();
    match err {
        E::Degraded { .. } => AppError::SpotifyUnauthorised { tool, message },
        E::Validation(_) => AppError::Validation { tool, message },
        _ => AppError::SpotifyUnreachable { tool, message },
    }
}
