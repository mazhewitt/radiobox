//! The spoken episode-list answer (`list_episodes`) and its MCP-facing core.
//!
//! Split out of [`super::bbc`] (shrink-on-touch): this half never plays and
//! never resolves a station — it resolves a programme, lists its newest
//! unheard episodes, and hands the multi-candidate question to
//! [`super::bbc_window::bbc_episode_offer_outcome`].

use std::sync::Arc;

use radiobox_voice::skill::{IntentVia, SkillFailure, SkillOutcome};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use serde_json::json;

use super::bbc::may_open_window;
use super::bbc_window::bbc_episode_offer_outcome;
use super::OrchestratorContext;
use crate::http::AppError;
use crate::server::ServerState;

/// The newest unheard episodes of a resolved programme, for both the spoken
/// list and the MCP `list_episodes` tool.
#[derive(Debug)]
pub(crate) struct EpisodeList {
    pub(crate) programme_id: String,
    /// At most three, newest unheard first. Empty means "everything recent
    /// has been heard" — a different answer from "this cannot be listed",
    /// which is the `Err` channel.
    pub(crate) episodes: Vec<crate::resolve::Episode>,
}

/// Resolve a programme name and list its newest unheard episodes.
///
/// The programme is resolved through exactly the ranking `play_audio` uses, so
/// the list names episodes of the programme a play request would have started.
/// A programme that cannot be listed — an ambiguous or unresolvable name, a
/// Tier 3 pick, an unavailable listing — is an `UnknownEntity`: the MCP
/// surface returns it as 404, and the voice path speaks
/// [`crate::skills::episode_play::CANNOT_LIST_PROMPT`].
///
/// Ambiguity is a refusal rather than a second question by design: a list is
/// already a question, and "which programme?" followed by "which episode?"
/// is the two-question loop [`may_open_window`] exists to prevent.
pub(crate) async fn execute_list_episodes(
    state: &Arc<ServerState>,
    tool: &str,
    name: &str,
) -> Result<EpisodeList, AppError> {
    let chosen = match crate::on_demand::resolve_programme(state, tool, name).await? {
        crate::on_demand::ProgrammeResolution::Chosen(pick) => pick,
        crate::on_demand::ProgrammeResolution::Ask(_) => {
            return Err(AppError::UnknownEntity {
                tool: tool.to_string(),
                message: format!("No confident match for on-demand query: {name}"),
            })
        }
    };
    let episodes = crate::on_demand::plan::plan_episode_list(state.config.as_ref(), &chosen)
        .await
        .ok_or_else(|| AppError::UnknownEntity {
            tool: tool.to_string(),
            message: format!("Cannot list the episodes of {name}"),
        })?;
    Ok(EpisodeList {
        programme_id: chosen.programme_id,
        episodes,
    })
}

/// A spoken list question ("what other More or Less episodes are there?").
///
/// Never plays. Three spoken shapes: the offer (with a window), "You've heard
/// everything recent." and "I can't list that programme's episodes." — the
/// last two with no window, because neither has anything to answer.
pub(super) async fn dispatch_list_episodes(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let name = match &resolved.playable {
        ResolvedPlayable::ListEpisodes { name } => name.clone(),
        _ => unreachable!(),
    };

    let spoken_only = |text: &str, episodes: &[crate::resolve::Episode]| SkillOutcome {
        reply_text: None,
        via,
        tool: Some("list_episodes".to_string()),
        result: json!({
            "heard_text": resolved.heard_text,
            "programme": name,
            "episodes": episodes
                .iter()
                .map(|e| json!({ "episode_pid": e.episode_pid, "title": e.title }))
                .collect::<Vec<_>>(),
        }),
        confirmation: Some(radiobox_voice::skill::Confirmation::text(text)),
        activation_args: json!({ "name": name }),
        attributed_skill: Some("bbc"),
        follow_up: None,
    };

    let list = match execute_list_episodes(&ctx.state, "list_episodes", &name).await {
        Ok(list) => list,
        Err(err) => {
            tracing::info!(
                query = %name,
                ?err,
                episode.decision = "list",
                "cannot list this programme's episodes"
            );
            return Ok(spoken_only(
                crate::skills::episode_play::CANNOT_LIST_PROMPT,
                &[],
            ));
        }
    };

    if list.episodes.is_empty() {
        return Ok(spoken_only(
            crate::skills::episode_play::EVERYTHING_HEARD_PROMPT,
            &[],
        ));
    }

    // A surface with no window still gets the titles — it simply cannot be
    // asked which one (spec: "the same request on a surface that cannot ask
    // SHALL return the titles and pids in the result without opening a
    // window").
    if !may_open_window(ctx) {
        let titles: Vec<&str> = list.episodes.iter().map(|e| e.title.as_str()).collect();
        let spoken = crate::skills::episode_play::list_statement(&titles);
        return Ok(spoken_only(&spoken, &list.episodes));
    }

    let first = list
        .episodes
        .first()
        .cloned()
        .expect("the empty case returned above");
    Ok(bbc_episode_offer_outcome(
        via,
        &crate::on_demand::EpisodeAsk {
            kind: crate::on_demand::EpisodeAskKind::ListOffer {
                candidates: list.episodes,
            },
            query: name.clone(),
            programme_id: list.programme_id,
            // Meaningless for a multi-candidate ask; see `EpisodeAskKind`.
            candidate: first.clone(),
            latest: first,
        },
    ))
}
