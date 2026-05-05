use std::sync::Arc;
use std::time::Duration;

use crate::server::{now_rfc3339, CachedDependencyHealth, DependencyHealth, ServerState};

#[derive(Clone, Copy)]
pub(crate) enum DependencyKey {
    Ollama,
    Resolver,
}

pub(crate) async fn dependency_health(state: &Arc<ServerState>, key: DependencyKey) -> DependencyHealth {
    {
        let cache = state.health_cache.read().await;
        let cached = match key {
            DependencyKey::Ollama => cache.ollama.as_ref(),
            DependencyKey::Resolver => cache.resolver.as_ref(),
        };
        if let Some(cached) = cached {
            if cached.cached_at.elapsed() < Duration::from_secs(5) {
                return cached.health.clone();
            }
        }
    }

    let health = match key {
        DependencyKey::Ollama => probe_ollama(state).await,
        DependencyKey::Resolver => probe_resolver(state).await,
    };

    let mut cache = state.health_cache.write().await;
    let entry = CachedDependencyHealth {
        cached_at: std::time::Instant::now(),
        health: health.clone(),
    };
    match key {
        DependencyKey::Ollama => cache.ollama = Some(entry),
        DependencyKey::Resolver => cache.resolver = Some(entry),
    }

    health
}

async fn probe_ollama(state: &Arc<ServerState>) -> DependencyHealth {
    let base_url =
        std::env::var("OLLAMA_BASE_URL").unwrap_or_else(|_| "http://localhost:11434".to_string());
    let url = format!("{}/api/tags", base_url.trim_end_matches('/'));
    match state.client.get(&url).send().await {
        Ok(resp) => DependencyHealth {
            reachable: resp.status().is_success(),
            base_url,
            last_check: now_rfc3339(),
            enabled: None,
            reason: (!resp.status().is_success()).then(|| format!("HTTP {}", resp.status())),
        },
        Err(err) => DependencyHealth {
            reachable: false,
            base_url,
            last_check: now_rfc3339(),
            enabled: None,
            reason: Some(err.to_string()),
        },
    }
}

async fn probe_resolver(state: &Arc<ServerState>) -> DependencyHealth {
    let base_url = state.config.resolver_url.clone();
    let url = format!("{}/health", base_url.trim_end_matches('/'));
    match state.client.get(&url).send().await {
        Ok(resp) => DependencyHealth {
            reachable: resp.status().is_success(),
            base_url,
            last_check: now_rfc3339(),
            enabled: None,
            reason: (!resp.status().is_success()).then(|| format!("HTTP {}", resp.status())),
        },
        Err(err) => DependencyHealth {
            reachable: false,
            base_url,
            last_check: now_rfc3339(),
            enabled: None,
            reason: Some(err.to_string()),
        },
    }
}

pub(crate) async fn dependency_health_tts(state: &Arc<ServerState>) -> DependencyHealth {
    {
        let cache = state.health_cache.read().await;
        if let Some(cached) = cache.tts.as_ref() {
            if cached.cached_at.elapsed() < Duration::from_secs(5) {
                return cached.health.clone();
            }
        }
    }

    let health = if let Some(tts_client) = state.tts_client.as_ref() {
        let base_url = tts_client.base_url().to_string();
        let enabled = tts_client.is_enabled();
        match tts_client.health().await {
            Ok(_) => DependencyHealth {
                reachable: true,
                base_url,
                last_check: now_rfc3339(),
                enabled: Some(enabled),
                reason: None,
            },
            Err(_) => DependencyHealth {
                reachable: false,
                base_url,
                last_check: now_rfc3339(),
                enabled: Some(enabled),
                reason: Some("TTS service unreachable".to_string()),
            },
        }
    } else {
        DependencyHealth {
            reachable: false,
            base_url: state.config.tts_url.clone(),
            last_check: now_rfc3339(),
            enabled: Some(false),
            reason: Some("TTS disabled".to_string()),
        }
    };

    let mut cache = state.health_cache.write().await;
    cache.tts = Some(CachedDependencyHealth {
        cached_at: std::time::Instant::now(),
        health: health.clone(),
    });

    health
}
