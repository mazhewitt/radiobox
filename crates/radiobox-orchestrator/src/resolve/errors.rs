use serde::Deserialize;
use std::fmt;

/// Error types returned by the resolver HTTP API.
#[derive(Debug)]
pub enum ResolverError {
    UnknownEntity(String),
    ResolverUnreachable(String),
    VpnUnavailable(String),
    BrowserUnavailable(String),
    TierExhausted { message: String, tried: Vec<String> },
    UpstreamBad(String),
    Validation(String),
}

impl fmt::Display for ResolverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolverError::UnknownEntity(msg) => write!(f, "unknown entity: {msg}"),
            ResolverError::ResolverUnreachable(msg) => write!(f, "resolver unreachable: {msg}"),
            ResolverError::VpnUnavailable(msg) => write!(f, "vpn unavailable: {msg}"),
            ResolverError::BrowserUnavailable(msg) => write!(f, "browser unavailable: {msg}"),
            ResolverError::TierExhausted { message, tried } => {
                write!(f, "all tiers exhausted: {message} (tried: {tried:?})")
            }
            ResolverError::UpstreamBad(msg) => write!(f, "upstream error: {msg}"),
            ResolverError::Validation(msg) => write!(f, "validation error: {msg}"),
        }
    }
}

impl std::error::Error for ResolverError {}

impl ResolverError {
    /// A transport failure talking to the resolver. reqwest's error text
    /// names the request URL; it is stripped so no resolver path leaks into
    /// an MCP envelope.
    pub fn transport(e: reqwest::Error) -> Self {
        ResolverError::ResolverUnreachable(e.without_url().to_string())
    }
}

/// Resolver error body as returned by /resolve and /play endpoints.
#[derive(Debug, Deserialize)]
struct ResolverErrorBody {
    error: ErrorDetails,
}

#[derive(Debug, Deserialize)]
struct ErrorDetails {
    kind: String,
    message: String,
    #[serde(default)]
    tried: Option<Vec<TriedTier>>,
}

#[derive(Debug, Deserialize)]
struct TriedTier {
    tier: String,
    reason: String,
}

pub(super) fn map_resolver_error(status: reqwest::StatusCode, body: &str) -> ResolverError {
    if let Ok(err_body) = serde_json::from_str::<ResolverErrorBody>(body) {
        let tried = err_body
            .error
            .tried
            .map(|tiers| tiers.into_iter().map(|t| t.tier).collect::<Vec<_>>());
        return match err_body.error.kind.as_str() {
            "unknown_entity" => ResolverError::UnknownEntity(err_body.error.message),
            "tier_exhausted" => ResolverError::TierExhausted {
                message: err_body.error.message,
                tried: tried.unwrap_or_default(),
            },
            "vpn_unavailable" => ResolverError::VpnUnavailable(err_body.error.message),
            "browser_unavailable" => ResolverError::BrowserUnavailable(err_body.error.message),
            "validation" => ResolverError::Validation(err_body.error.message),
            _ => ResolverError::UpstreamBad(err_body.error.message),
        };
    }
    match status {
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => {
            ResolverError::UnknownEntity(format!("resolver rejected access: {body}"))
        }
        reqwest::StatusCode::NOT_FOUND => {
            ResolverError::UnknownEntity(format!("resolver returned 404: {body}"))
        }
        reqwest::StatusCode::UNPROCESSABLE_ENTITY | reqwest::StatusCode::BAD_GATEWAY => {
            ResolverError::UpstreamBad(format!("resolver error {status}: {body}"))
        }
        _ => ResolverError::ResolverUnreachable(format!("resolver returned {status}: {body}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_resolver_error_unknown_entity() {
        let body = r#"{"error":{"kind":"unknown_entity","message":"not found"}}"#;
        let err = map_resolver_error(reqwest::StatusCode::NOT_FOUND, body);
        match err {
            ResolverError::UnknownEntity(msg) => assert_eq!(msg, "not found"),
            _ => panic!("expected UnknownEntity"),
        }
    }

    #[test]
    fn map_resolver_error_tier_exhausted() {
        let body = r#"{"error":{"kind":"tier_exhausted","message":"all failed","tried":[{"tier":"tier1","reason":"nope"}]}}"#;
        let err = map_resolver_error(reqwest::StatusCode::UNPROCESSABLE_ENTITY, body);
        match err {
            ResolverError::TierExhausted { message, tried } => {
                assert_eq!(message, "all failed");
                assert_eq!(tried, vec!["tier1"]);
            }
            _ => panic!("expected TierExhausted"),
        }
    }
}
