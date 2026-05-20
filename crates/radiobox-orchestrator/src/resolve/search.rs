use crate::config::Config;

use super::errors::ResolverError;
use super::{resolver_base, vm_client};

/// Search the BBC Sounds archive (still uses /resolve internally).
pub async fn search(cfg: &Config, query: &str) -> Result<String, ResolverError> {
    if cfg.dry_run {
        return Ok(format!("dry-run search for '{query}'"));
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/resolve", resolver_base(cfg));

    let resp = client
        .get(&url)
        .query(&[("q", query)])
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let body = resp.text().await.unwrap_or_default();
    Ok(body)
}
