use anyhow::{bail, Result};
use radiobox_common::podcasts;
use radiobox_common::types::{ResolvedContent, ContentType, Tier};

use crate::config::Config;

/// Fetch a podcast's RSS feed and resolve the latest episode's audio URL.
pub async fn resolve_podcast(cfg: &Config, programme_id: &str, name: &str) -> Result<ResolvedContent> {
    let url = if let Ok(base) = std::env::var("RADIOBOX_RSS_BASE_URL") {
        format!("{}/{}.rss", base.trim_end_matches('/'), programme_id)
    } else {
        podcasts::rss_url(programme_id)
    };
    let client = cfg.plain_client()?;

    let resp = client.get(&url).send().await?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        bail!("No RSS feed for programme {programme_id} (may be a BBC Sounds exclusive)");
    }

    let status = resp.status();
    if !status.is_success() {
        bail!("RSS feed returned HTTP {status} for {url}");
    }

    let body = resp.bytes().await?;
    let feed = feed_rs::parser::parse(&body[..])
        .map_err(|e| anyhow::anyhow!("Failed to parse RSS feed: {e}"))?;

    // Find the first entry with an audio enclosure
    for entry in &feed.entries {
        for link in &entry.media {
            for content in &link.content {
                if let Some(ref url) = content.url {
                    let title = entry.title.as_ref()
                        .map(|t| t.content.clone())
                        .unwrap_or_else(|| name.to_string());

                    return Ok(ResolvedContent {
                        content_type: ContentType::Podcast,
                        title: format!("{name} — {title}"),
                        stream_url: url.to_string(),
                        tier: Tier::Rss,
                    });
                }
            }
        }

        // Also check link entries with enclosure-style content
        for link in &entry.links {
            if link.media_type.as_deref().map_or(false, |t| t.starts_with("audio/")) {
                let title = entry.title.as_ref()
                    .map(|t| t.content.clone())
                    .unwrap_or_else(|| name.to_string());

                return Ok(ResolvedContent {
                    content_type: ContentType::Podcast,
                    title: format!("{name} — {title}"),
                    stream_url: link.href.clone(),
                    tier: Tier::Rss,
                });
            }
        }
    }

    bail!("RSS feed for {programme_id} has no audio enclosures")
}
