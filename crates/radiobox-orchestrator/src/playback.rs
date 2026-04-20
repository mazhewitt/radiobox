use anyhow::Result;
use radiobox_common::types::{ResolvedContent, Tier};

use crate::config::Config;

mod dry_run;
mod local_mpv;
mod vm_mpv;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackTarget {
    LocalMpv,
    VmMpv,
    DryRun,
}

/// Play resolved content. Tier 3 already started in-browser playback during
/// resolution; Tier 1/2 dispatches to the configured `PlaybackTarget`.
pub async fn play(cfg: &Config, content: &ResolvedContent) -> Result<()> {
    match content.tier {
        Tier::Browser => {
            println!("Playback started in browser");
            Ok(())
        }
        Tier::Rss | Tier::BbcApi => match cfg.playback_target {
            PlaybackTarget::LocalMpv => {
                local_mpv::play(&content.stream_url, cfg.socks_proxy.as_deref()).await
            }
            PlaybackTarget::VmMpv => vm_mpv::play(cfg, &content.stream_url).await,
            PlaybackTarget::DryRun => dry_run::play(cfg, content).await,
        },
    }
}
