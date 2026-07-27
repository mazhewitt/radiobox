//! Bridge from `radiobox_voice::intent()` output into the existing
//! resolve+playback pipeline.

use anyhow::{bail, Result};
use radiobox_common::types::ContentType;
use radiobox_voice::{Input, PlaybackAction, ResolvedCommand, ResolvedPlayable, VoiceConfig};
use std::time::Instant;

use crate::config::Config;
use crate::resolve;

pub async fn run(cfg: &Config, voice_cfg: &VoiceConfig, input: Input) -> Result<()> {
    let started = Instant::now();

    let resolved = radiobox_voice::intent(input, voice_cfg).await?;
    let elapsed = started.elapsed();
    eprintln!(
        "voice[text] {}ms — heard: {:?}",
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
            let envelope = resolve::play(cfg, ContentType::LiveRadio, id).await?;
            println!(
                "Playing via {}: {}",
                envelope.source.as_deref().unwrap_or("unknown"),
                envelope.title.as_deref().unwrap_or("unknown")
            );
            println!("State: {}", envelope.state);
            Ok(())
        }
        ResolvedPlayable::Audio(name) => {
            let envelope = resolve::play(cfg, ContentType::Audio, name).await?;
            println!(
                "Playing via {}: {}",
                envelope.source.as_deref().unwrap_or("unknown"),
                envelope.title.as_deref().unwrap_or("unknown")
            );
            println!("State: {}", envelope.state);
            Ok(())
        }
        ResolvedPlayable::Search(query) => {
            let results = resolve::search(cfg, query).await?;
            println!("Search results for '{}':\n{}", query, results);
            Ok(())
        }
        ResolvedPlayable::Playback(action) => {
            match action {
                PlaybackAction::Pause => {
                    let envelope = resolve::pause(cfg).await?;
                    println!("Paused: state={}", envelope.state);
                }
                PlaybackAction::Stop => {
                    let envelope = resolve::stop(cfg).await?;
                    println!("Stopped: state={}", envelope.state);
                }
                PlaybackAction::Resume => {
                    // Resume requires knowing the last-played content; not available in CLI mode.
                    bail!(
                        "resume requires the last-played content name (not available in CLI mode)"
                    )
                }
                PlaybackAction::BackToLive => {
                    use crate::resolve::{seek, SeekMode, SeekOutcome};
                    match seek(cfg, 0, SeekMode::LiveEdge).await? {
                        SeekOutcome::Ok { swapped, .. } => {
                            println!("Back to live: swapped={}", swapped.unwrap_or(false));
                        }
                        SeekOutcome::NoActiveLivePlayback | SeekOutcome::NoActivePlayback => {
                            println!("Nothing's playing live")
                        }
                        SeekOutcome::OutOfBuffer { .. } => {
                            bail!("unexpected OutOfBuffer for live_edge mode")
                        }
                    }
                }
                other => {
                    println!("playback_control: {}", action_label(*other));
                    bail!(
                        "playback_control action '{}' is not yet supported in CLI mode",
                        action_label(*other)
                    )
                }
            }
            Ok(())
        }
        ResolvedPlayable::NowPlaying => {
            let state: serde_json::Value = resolve::playback_state(cfg).await?;
            println!(
                "Now playing: state={}, title={}, source={}",
                state
                    .get("state")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown"),
                state
                    .get("title")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown"),
                state
                    .get("source")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown"),
            );
            Ok(())
        }
        ResolvedPlayable::AddToShoppingList(item) => {
            // CLI mode: construct a one-shot bridge client from config.
            let normalized = crate::whatsapp::normalize_item(item)
                .ok_or_else(|| anyhow::anyhow!("item is empty after normalization"))?;
            if cfg.shopping_list_group_jid.is_empty() {
                bail!("RADIOBOX_SHOPPING_LIST_GROUP_JID is not configured");
            }
            let client = crate::whatsapp::BridgeClient::new(cfg.whatsapp_bridge_url.clone());
            match client.send(&cfg.shopping_list_group_jid, &normalized).await {
                Ok(send) => {
                    println!(
                        "Added '{normalized}' to shopping list (bridge: {})",
                        send.bridge_message
                    );
                    Ok(())
                }
                Err(e) => bail!("WhatsApp send failed: {e:?}"),
            }
        }
        // voice-timers — CLI bridge does not own a TimerService; refuse
        // explicitly so adding a timer command via `radiobox say` doesn't
        // silently no-op. The HTTP `/say` and `/listen` paths are the
        // supported surface.
        ResolvedPlayable::StartTimer { .. }
        | ResolvedPlayable::CancelTimer
        | ResolvedPlayable::PauseTimer
        | ResolvedPlayable::ResumeTimer
        | ResolvedPlayable::ExtendTimer { .. }
        | ResolvedPlayable::QueryTimer
        | ResolvedPlayable::StopEverything => {
            bail!(
                "timer commands are only supported via the HTTP server's /say and /listen \
                 endpoints; use `radiobox server` and POST instead"
            );
        }
        ResolvedPlayable::WeatherQuery { .. } => {
            bail!(
                "weather queries are only supported via the HTTP server's /say and /listen \
                 endpoints; use `radiobox server` and POST instead"
            );
        }
        ResolvedPlayable::PlaySpotify { .. } => {
            bail!(
                "Spotify playback is only supported via the HTTP server's /say and /listen \
                 endpoints; use `radiobox server` and POST instead"
            );
        }
        ResolvedPlayable::Calculate { .. } | ResolvedPlayable::Convert { .. } => {
            bail!(
                "maths commands are only supported via the HTTP server's /say and /listen \
                 endpoints; use `radiobox server` and POST instead"
            );
        }
        ResolvedPlayable::WasteCollectionQuery { .. } => {
            bail!(
                "waste-collection queries are only supported via the HTTP server's /say and \
                 /listen endpoints; use `radiobox server` and POST instead"
            );
        }
        ResolvedPlayable::ControlLightsZoneSet { .. } => {
            bail!(
                "lighting control is only supported via the HTTP server's /say and /listen \
                 endpoints (needs the LightsRuntime built at orchestrator boot); use \
                 `radiobox server` and POST instead"
            );
        }
        ResolvedPlayable::Help { .. } => {
            bail!(
                "voice help is only supported via the HTTP server's /say and /listen \
                 endpoints (needs the HelpCatalog built at orchestrator boot); use \
                 `radiobox server` and POST instead"
            );
        }
    }
}

fn action_label(a: PlaybackAction) -> &'static str {
    match a {
        PlaybackAction::Pause => "pause",
        PlaybackAction::Resume => "resume",
        PlaybackAction::ResumeProvider(_) => "resume provider",
        PlaybackAction::Stop => "stop",
        PlaybackAction::Next => "next",
        PlaybackAction::Previous => "previous",
        PlaybackAction::Restart => "restart",
        PlaybackAction::BackToLive => "back to live",
        PlaybackAction::VolumeUp => "volume up",
        PlaybackAction::VolumeDown => "volume down",
        PlaybackAction::SeekRelative { .. } => "seek relative",
        PlaybackAction::VolumeSet(_) => "volume set",
    }
}
