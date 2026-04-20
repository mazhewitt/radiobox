use anyhow::{bail, Result};
use radiobox_common::types::ResolvedContent;

use crate::config::Config;

pub async fn play(cfg: &Config, content: &ResolvedContent) -> Result<()> {
    let url = &content.stream_url;
    if url.is_empty() {
        bail!(
            "dry-run: tool={} entity={:?} — no stream URL to HEAD",
            content.tier,
            content.title
        );
    }

    let has_proxy = cfg.socks_proxy.is_some();
    let client = if has_proxy {
        cfg.proxied_client()?
    } else {
        cfg.plain_client()?
    };

    let status = client
        .head(url)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("dry-run HEAD {url} failed: {e}"))?
        .status()
        .as_u16();

    let decision = match status {
        200 | 206 | 301 | 302 => "ok",
        403 if has_proxy => "ok-via-proxy",
        other => {
            eprintln!(
                "dry-run: tool={} entity={:?} url={url} status={other} decision=fail",
                content.tier, content.title
            );
            bail!(
                "dry-run: HEAD {url} returned {other} (proxy={}); expected 200/206/301/302, or 403 with proxy",
                if has_proxy { "yes" } else { "no" }
            );
        }
    };

    eprintln!(
        "dry-run: tool={} entity={:?} url={url} status={status} decision={decision}",
        content.tier, content.title
    );
    Ok(())
}
