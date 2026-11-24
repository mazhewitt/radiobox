//! Bare episode STEPPING — the regex claim ("play the one before") and the
//! dispatch that plays a known episode of a known programme.
//!
//! Split out of [`super::bbc`], which owns the closed live-radio vocabulary
//! and the scoped extraction policy: this half never resolves a candidate and
//! never calls the model. The programme travels as the pid we remember
//! playing, the direction travels as the `episode` token, and
//! [`crate::skills::episode_step`] (pure) decides which episode that is.

use radiobox_common::types::ContentType;
use radiobox_voice::skill::{IntentVia, SkillFailure, SkillOutcome};
use serde_json::json;

use super::bbc::{
    attach_tts, bbc_episode_offer_outcome, episode_miss_failure, may_open_window,
    spoken_play_failure,
};
use super::shared::normalise_utterance;
use super::OrchestratorContext;
use crate::confirmation::dispatch_confirmation;
use crate::http::map_resolve_error;
use crate::resolve;
use crate::skills::episode_step::MissReason;

/// The bare stepping phrasings, over the normalised utterance (design D6).
///
/// Anchored end to end and requiring the "one" / "episode" noun: the bare
/// verbs `next` / `previous` must stay `PlaybackControlSkill`'s, and a phrase
/// that names a programme ("play the previous More or Less") belongs to the
/// scoped extraction, not here. The captured `d` is the direction WORD, which
/// is handed on as the `episode` token exactly as the model would have
/// extracted it — `classify_episode_selector` is the single place that knows
/// what the words mean.
static STEP_PATTERNS: std::sync::LazyLock<Vec<regex::Regex>> = std::sync::LazyLock::new(|| {
    vec![
        // "play the one before", "the one after"
        regex::Regex::new(
            r"^(?:play |put on )?(?:the |an? )?(?:one|episode) (?P<d>before|after)$",
        )
        .unwrap(),
        // "play the previous one", "an older episode", "the later one"
        regex::Regex::new(
            r"^(?:play |put on )?(?:the |an? )?(?P<d>previous|next|older|newer|earlier|later) (?:one|episode)$",
        )
        .unwrap(),
    ]
});

/// The `episode` selector token for a bare stepping phrase, or `None` when
/// this utterance is not one. `later` is the only word the selector
/// vocabulary does not know, and it means `next`.
pub(super) fn step_selector_token(text: &str) -> Option<String> {
    let normalised = normalise_utterance(text);
    for re in STEP_PATTERNS.iter() {
        if let Some(caps) = re.captures(&normalised) {
            let word = caps.name("d")?.as_str();
            return Some(match word {
                "later" => "next".to_string(),
                other => other.to_string(),
            });
        }
    }
    None
}

/// The remembered BBC on-demand item a bare stepping phrase steps within.
pub(super) struct SteppableProgramme {
    pub(super) programme_id: String,
    /// The spoken programme label — the confirmation body, never re-resolved.
    pub(super) title: String,
}

/// The claim gate of design D6: BBC is the current provider AND the last BBC
/// item was on-demand with a programme id (Tier 1 records one; a Tier 3 brand
/// does not, and has no listing to step through).
pub(super) async fn current_bbc_on_demand(ctx: &OrchestratorContext) -> Option<SteppableProgramme> {
    if ctx.state.playback.current_provider().await != crate::spotify::Provider::Bbc {
        return None;
    }
    let last = ctx.state.playback.last_bbc().await?;
    if last.kind != crate::server::BbcContentKind::OnDemand {
        return None;
    }
    // The confirmation body and the re-sent candidate title are the
    // PROGRAMME, which `LastBbc::programme_label` supplies: the recorded
    // `programme_title`, or — for a pre-upgrade memory that has none — the
    // left half of `station_or_title`. That field carries the resolver's play
    // envelope title, whose shape is timing-dependent (the composed
    // "<programme> — <episode>" when the reply beats mpv's
    // `media-title` event, the bare episode title when it does not), so the
    // split recovers the programme from the compound form and is a no-op for
    // the bare one.
    let title = last.programme_label().to_string();
    Some(SteppableProgramme {
        programme_id: last.programme_id?,
        title,
    })
}

/// Dispatch a bare stepping phrase: the selection planner straight onto the
/// known programme id, with no `/resolve/candidates` call.
///
/// A listing that cannot be fetched falls open exactly as the named request
/// does: the heard-aware no-selector plan for the same programme (the spec's
/// "Listing unavailable with a selector falls open to the newest", reached
/// through "the same behaviour as if the programme had been named"). A miss
/// is reserved for a selector that resolved NOTHING against a listing we
/// actually read.
pub(super) async fn dispatch_episode_step(
    ctx: &OrchestratorContext,
    programme: &SteppableProgramme,
    selector: &crate::episode_selector::EpisodeSelector,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let cfg = ctx.state.config.as_ref();
    let can_ask = may_open_window(ctx);
    let candidate = step_candidate(&programme.programme_id, &programme.title);
    // `None` back from the stepping planner is "the listing was unavailable",
    // which fails open onto the no-selector path — exactly what the named
    // request does (`on_demand::execute`), and the spec requires the bare
    // phrase to behave "as if the programme had been named".
    let plan = match crate::on_demand::plan::plan_selected_episode(
        cfg,
        &candidate,
        selector,
        &programme.title,
        can_ask,
    )
    .await
    {
        Some(plan) => plan,
        None => {
            crate::on_demand::plan::plan_episode(cfg, &candidate, &programme.title, can_ask).await
        }
    };

    match plan {
        crate::on_demand::plan::EpisodePlan::Play {
            episode_pid,
            title,
            resume_from_s,
            announcement,
            named,
        } => {
            // A stepped-to episode is always named; one reached by the
            // fail-open heard-aware path is named only when it resumes — and
            // whether it resumes is not known until the seek has been tried,
            // so `play_known_episode` applies that rule, not this arm.
            play_known_episode(
                ctx,
                &programme.programme_id,
                &programme.title,
                Some(&episode_pid),
                Some(&title),
                named,
                resume_from_s,
                announcement,
                via,
            )
            .await
        }
        crate::on_demand::plan::EpisodePlan::Ask(ask) if can_ask => {
            Ok(bbc_episode_offer_outcome(via, &ask))
        }
        crate::on_demand::plan::EpisodePlan::Ask(_) => {
            Err(episode_miss_failure(ctx, &programme.title, MissReason::OutOfRange).await)
        }
        crate::on_demand::plan::EpisodePlan::Miss(reason) => {
            Err(episode_miss_failure(ctx, &programme.title, reason).await)
        }
        // The fail-open path's "play the newest as before": no pid, no seek.
        crate::on_demand::plan::EpisodePlan::AsToday => {
            play_known_episode(
                ctx,
                &programme.programme_id,
                &programme.title,
                None,
                None,
                false,
                None,
                None,
                via,
            )
            .await
        }
    }
}

/// The chosen-candidate body for a programme we already know by pid. The
/// resolver's schema requires a non-empty `href` (`minLength: 1`); the brand
/// href is what the cold-resume path sends.
fn step_candidate(programme_id: &str, title: &str) -> crate::ranking::Candidate {
    crate::ranking::Candidate {
        programme_id: programme_id.to_string(),
        title: title.to_string(),
        href: format!("/sounds/brand/{programme_id}"),
        source: Some("tier1".to_string()),
        score: None,
        phonetic: false,
    }
}

/// Play one known episode of one known programme: the shared play / seek /
/// record / confirm tail of the answer turn and the stepping turn. Neither
/// resolves a candidate; both already hold the pid.
#[allow(clippy::too_many_arguments)]
pub(super) async fn play_known_episode(
    ctx: &OrchestratorContext,
    programme_id: &str,
    spoken_label: &str,
    episode_pid: Option<&str>,
    episode_title: Option<&str>,
    // `named`: the episode was chosen by a SELECTOR, so it is named whether or
    // not it resumes. An unnamed episode's title is spoken only alongside a
    // resume suffix, and so is dropped when the seek below fails.
    named: bool,
    mut resume_from_s: Option<u32>,
    announcement: Option<crate::skills::episode_play::Announcement>,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let cfg = ctx.state.config.as_ref();
    let candidate = step_candidate(programme_id, spoken_label);
    let mut envelope = match resolve::play_chosen(cfg, &candidate, episode_pid).await {
        Ok(envelope) => envelope,
        Err(err) => {
            return Err(spoken_play_failure(ctx, map_resolve_error("play_audio", err)).await)
        }
    };
    // Mixed-deploy tolerance: a resolver older than the play-response identity
    // contract replies `{state,title,source,started_at}` only. We chose this
    // programme and this pid, so fill what it omitted rather than recording a
    // memory that cannot be stepped from again.
    envelope.backfill_on_demand_identity(programme_id, episode_pid);

    if let Some(position_s) = resume_from_s {
        if envelope.state == "playing" {
            if let Err(err) = resolve::seek(cfg, position_s, resolve::SeekMode::Absolute).await {
                tracing::warn!(
                    ?err,
                    position_s,
                    episode.seek_failed = true,
                    "episode resume seek failed; playing from the start"
                );
                // Playing from the start: neither the confirmation nor the
                // envelope may claim a position we did not reach.
                resume_from_s = None;
            }
        }
    }

    let mut result = json!({
        "heard_text": spoken_label,
        "title": envelope.title,
        "tier": envelope.tier,
        "source": envelope.source,
        "state": envelope.state,
        "programme": spoken_label,
        "chosen_programme_id": programme_id,
    });
    if let Some(pid) = episode_pid {
        result["episode_pid"] = json!(pid);
    }
    if let Some(position_s) = resume_from_s {
        result["resume_from_s"] = json!(position_s);
    }

    crate::http::record_bbc_play(
        &ctx.state,
        "play_audio",
        &ContentType::Audio,
        spoken_label,
        &envelope,
    )
    .await;
    ctx.state
        .apply_content_eq(crate::eq::classify_bbc(
            spoken_label,
            crate::server::BbcContentKind::OnDemand,
        ))
        .await;

    // Computed after the seek outcome is known, exactly as
    // `on_demand::execute` does: a failed seek drops the title along with the
    // position that justified it.
    let episode_title = if named {
        episode_title
    } else {
        resume_from_s.and(episode_title)
    };
    let confirmation_text = crate::skills::episode_play::episode_confirmation(
        spoken_label,
        episode_title,
        resume_from_s,
        announcement.map(crate::skills::episode_play::Announcement::sentence),
    );
    // Recorded on the envelope as well as spoken: the HTTP surface (and the
    // tests) can then see the exact string that went to TTS.
    result["spoken_confirmation"] = json!(confirmation_text);
    if let Some(tts) = dispatch_confirmation(&ctx.state, &confirmation_text).await {
        attach_tts(&mut result, tts);
    }

    ctx.state
        .playback
        .switch_provider(crate::spotify::Provider::Bbc)
        .await;
    ctx.state
        .conversation
        .note_provider_playing(crate::spotify::Provider::Bbc)
        .await;

    Ok(SkillOutcome {
        reply_text: None,
        via,
        tool: Some("play_audio".to_string()),
        result,
        confirmation: None,
        activation_args: json!({ "name": spoken_label }),
        attributed_skill: Some("bbc"),
        follow_up: None,
    })
}
