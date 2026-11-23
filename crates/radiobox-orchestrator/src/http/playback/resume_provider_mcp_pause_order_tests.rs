//! MCP-adapter test for `dispatch_resume_provider_mcp`: on the duck-less MCP
//! path, a provider-named resume of BBC while Spotify is the current provider
//! pauses Spotify BEFORE the BBC resume reaches the resolver.
use std::sync::{Arc, Mutex};

use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use radiobox_common::tool_schemas::ResumeProviderTarget;

use crate::config::Config;
use crate::resolve::contracts::contract;
use crate::server::{BbcContentKind, LastBbc};
use crate::spotify::Provider;

use super::dispatch_resume_provider_mcp;
use super::tests_common::{spotify_state_with_config, test_config};

/// Responds with `response` and appends `label` to the shared call log, so
/// the order in which the two mock servers were hit can be asserted.
struct Recording {
    label: &'static str,
    log: Arc<Mutex<Vec<&'static str>>>,
    response: ResponseTemplate,
}

impl Respond for Recording {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        self.log.lock().unwrap().push(self.label);
        self.response.clone()
    }
}

// spec: provider-named-resume/mcp-path-defensively-pauses-the-outgoing-provider
#[tokio::test]
async fn mcp_resume_bbc_pauses_spotify_before_resuming_bbc() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let resolver = MockServer::start().await;
    let log: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));

    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(Recording {
            label: "bbc_resume",
            log: log.clone(),
            response: ResponseTemplate::new(200).set_body_json(contract("unpause/playing")),
        })
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(Recording {
            label: "bbc_resume",
            log: log.clone(),
            response: ResponseTemplate::new(500),
        })
        .expect(0)
        .mount(&resolver)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .respond_with(Recording {
            label: "spotify_pause",
            log: log.clone(),
            response: ResponseTemplate::new(204),
        })
        .expect(1)
        .mount(&api)
        .await;

    let state = spotify_state_with_config(
        Config {
            resolver_url: resolver.uri(),
            ..test_config()
        },
        &dir,
        &accounts,
        &api,
    )
    .await;
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "The Food Programme".to_string(),
            programme_id: Some("b006qnmr".to_string()),
            episode_pid: Some("m0016abc".to_string()),
            programme_title: None,
        })
        .await;
    // WHEN precondition: Spotify is the current provider.
    assert_eq!(state.playback.current_provider().await, Provider::Spotify);

    let value = dispatch_resume_provider_mcp(&state, Some(ResumeProviderTarget::Bbc))
        .await
        .expect("ok envelope");

    assert_eq!(value["outcome"], "bbc_on_demand");
    assert_eq!(
        *log.lock().unwrap(),
        vec!["spotify_pause", "bbc_resume"],
        "Spotify must be paused before BBC resumes"
    );
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);
}
