use std::sync::Arc;
use std::time::Duration;

use crate::server::{
    now_rfc3339, CachedDependencyHealth, DependencyHealth, ServerState, WhatsAppHealth,
};

#[derive(Clone, Copy)]
pub(crate) enum DependencyKey {
    Ollama,
    Resolver,
}

pub(crate) async fn dependency_health(
    state: &Arc<ServerState>,
    key: DependencyKey,
) -> DependencyHealth {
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
    let base_url = state.config.subsystems.ollama_base_url.clone();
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

/// Probe the WhatsApp bridge's `/api/health` endpoint. Per design.md D6 we do
/// NOT enumerate groups here — the Go bridge has no list_chats over HTTP, so
/// a misconfigured `RADIOBOX_SHOPPING_LIST_GROUP_JID` only surfaces on the
/// first send attempt. `reachable` here means the bridge HTTP server is up;
/// 503 (= not yet authenticated) still counts as reachable.
pub(crate) async fn dependency_health_whatsapp(state: &Arc<ServerState>) -> WhatsAppHealth {
    {
        let cache = state.health_cache.read().await;
        if let Some(cached) = cache.whatsapp.as_ref() {
            if cached.cached_at.elapsed() < Duration::from_secs(5) {
                let inbound_last_seen_at = state.inbound_last_seen_at.read().await.clone();
                return whatsapp_health_from_dependency(
                    state,
                    &cached.health,
                    inbound_last_seen_at,
                );
            }
        }
    }

    let dep = match state.whatsapp_client.health().await {
        Ok(report) => DependencyHealth {
            reachable: true,
            base_url: state.whatsapp_client.base_url().to_string(),
            last_check: now_rfc3339(),
            enabled: None,
            // whatsapp-bridge-stability/06: prefer the bridge's own reason.
            reason: (!report.connected).then(|| {
                report
                    .reason
                    .clone()
                    .unwrap_or_else(|| "bridge HTTP up but not authenticated".to_string())
            }),
        },
        Err(err) => DependencyHealth {
            reachable: false,
            base_url: state.whatsapp_client.base_url().to_string(),
            last_check: now_rfc3339(),
            enabled: None,
            reason: Some(match err {
                crate::whatsapp::BridgeError::Unreachable(m) => m,
                crate::whatsapp::BridgeError::SendFailed(m) => m,
            }),
        },
    };

    let mut cache = state.health_cache.write().await;
    cache.whatsapp = Some(CachedDependencyHealth {
        cached_at: std::time::Instant::now(),
        health: dep.clone(),
    });

    let inbound_last_seen_at = state.inbound_last_seen_at.read().await.clone();
    whatsapp_health_from_dependency(state, &dep, inbound_last_seen_at)
}

fn whatsapp_health_from_dependency(
    state: &Arc<ServerState>,
    dep: &DependencyHealth,
    inbound_last_seen_at: Option<String>,
) -> WhatsAppHealth {
    WhatsAppHealth {
        reachable: dep.reachable,
        base_url: dep.base_url.clone(),
        last_check: dep.last_check.clone(),
        group_jid: state.config.shopping_list_group_jid.clone(),
        control_group_jid: state.config.control_group_jid.clone(),
        inbound_listener: true,
        inbound_last_seen_at,
        reason: dep.reason.clone(),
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
