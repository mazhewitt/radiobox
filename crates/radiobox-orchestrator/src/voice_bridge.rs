//! Bridge from `radiobox_voice::intent()` output into the existing
//! resolve+playback pipeline.

use anyhow::{bail, Result};
use radiobox_common::types::ContentType;
use radiobox_voice::{Input, PlaybackAction, ResolvedCommand, ResolvedPlayable, VoiceConfig};
use std::time::Instant;

use crate::config::Config;
use crate::playback;
use crate::resolve;

pub async fn run(cfg: &Config, voice_cfg: &VoiceConfig, input: Input) -> Result<()> {
    let started = Instant::now();
    let is_audio = matches!(input, Input::Audio(_));

    let resolved = radiobox_voice::intent(input, voice_cfg).await?;
    let elapsed = started.elapsed();
    let mode = if is_audio { "audio" } else { "text" };
    eprintln!(
        "voice[{mode}] {}ms — heard: {:?}",
        elapsed.as_millis(),
        resolved.heard_text
    );

    dispatch(cfg, &resolved).await
}

/// Dispatch a pre-resolved voice command through the resolve+playback pipeline.
/// Exposed so tests can drive it with a stubbed `ResolvedCommand`.
pub async fn dispatch(cfg: &Config, resolved: &ResolvedCommand) -> Result<()> {
    match &resolved.playable {
        ResolvedPlayable::LiveStation(id) => {
            let resolved = resolve::resolve(cfg, ContentType::LiveRadio, id).await?;
            println!("Resolved via {}: {}", resolved.tier, resolved.title);
            if !resolved.stream_url.is_empty() {
                println!("Stream: {}", resolved.stream_url);
            }
            playback::play(cfg, &resolved).await
        }
        ResolvedPlayable::Podcast(id) => {
            let resolved = resolve::resolve(cfg, ContentType::Podcast, id).await?;
            println!("Resolved via {}: {}", resolved.tier, resolved.title);
            if !resolved.stream_url.is_empty() {
                println!("Stream: {}", resolved.stream_url);
            }
            playback::play(cfg, &resolved).await
        }
        ResolvedPlayable::Programme(name) => {
            // No canonical ID yet for on-demand programmes — fall through to
            // the existing on-demand path, which drops into Tier-3 search.
            let resolved = resolve::resolve(cfg, ContentType::OnDemand, name).await?;
            println!("Resolved via {}: {}", resolved.tier, resolved.title);
            playback::play(cfg, &resolved).await
        }
        ResolvedPlayable::Search(query) => {
            // Surface search results directly; playback from search is not yet implemented.
            let resolved = resolve::resolve(cfg, ContentType::OnDemand, query).await;
            match resolved {
                Ok(r) => {
                    println!("Resolved via {}: {}", r.tier, r.title);
                    playback::play(cfg, &r).await
                }
                Err(e) => {
                    // The current Tier-3 search path errors after printing results;
                    // that is the intended surface for now.
                    Err(e)
                }
            }
        }
        ResolvedPlayable::Playback(action) => {
            // Playback control across mpv/browser is Phase 4+ work; report
            // what we would do so the command surface is visible.
            println!("playback_control: {}", action_label(*action));
            bail!("playback_control execution is not yet wired to mpv/browser (tracked for Phase 4)")
        }
        ResolvedPlayable::NowPlaying => {
            println!("now_playing: reporting is not yet implemented");
            bail!("now_playing execution is not yet wired (tracked for Phase 4)")
        }
    }
}

fn action_label(a: PlaybackAction) -> &'static str {
    match a {
        PlaybackAction::Pause => "pause",
        PlaybackAction::Resume => "resume",
        PlaybackAction::Stop => "stop",
        PlaybackAction::VolumeUp => "volume up",
        PlaybackAction::VolumeDown => "volume down",
        PlaybackAction::Next => "next",
        PlaybackAction::Previous => "previous",
    }
}
