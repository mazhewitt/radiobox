//! Shelly Gen1 backend (`SHSW-1`, fw 1.x).
//!
//! Single endpoint per relay: `GET /relay/<channel>?turn=on|off`. The
//! response is a JSON status blob; we treat any 2xx as success and
//! everything else (4xx/5xx/timeout) as failure. A zone fans out N
//! concurrent calls and folds the results into one [`ZoneOutcome`] per
//! the success-if-any policy.
//!
//! Gen confirmation: both kitchen relays were recce'd 2026-05-25 — both
//! are Gen1. Gen2's RPC shape (`POST /rpc/Switch.Set`) is intentionally
//! out of scope; growing the backend is a future change.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Client;
use tokio::task::JoinSet;
use tracing::warn;

use super::zone::{DeviceError, LightCommand, LightZone, ZoneOutcome};
use crate::config::ShellyCredentials;

/// Per-device timeout. LAN latency is sub-100 ms in practice; the relay
/// itself responds promptly. 1500 ms is the spec's stated value and
/// comfortably absorbs a momentary Wi-Fi blip without serialising the
/// zone behind a hung device.
const PER_DEVICE_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone)]
pub struct ShellyDevice {
    pub ip: IpAddr,
    pub channel: u8,
    /// Test seam (see `ShellyDeviceConfig::port`); `None` = port 80.
    pub port: Option<u16>,
}

impl ShellyDevice {
    fn label(&self) -> String {
        format!("{}#{}", self.ip, self.channel)
    }

    fn url(&self, on: bool) -> String {
        let turn = if on { "on" } else { "off" };
        match self.port {
            None => format!("http://{}/relay/{}?turn={}", self.ip, self.channel, turn),
            Some(port) => format!(
                "http://{}:{}/relay/{}?turn={}",
                self.ip, port, self.channel, turn
            ),
        }
    }
}

pub struct ShellyZone {
    name: String,
    devices: Vec<ShellyDevice>,
    http: Arc<Client>,
    credentials: Option<ShellyCredentials>,
}

impl ShellyZone {
    pub fn new(
        name: String,
        devices: Vec<ShellyDevice>,
        http: Arc<Client>,
        credentials: Option<ShellyCredentials>,
    ) -> Self {
        Self {
            name,
            devices,
            http,
            credentials,
        }
    }
}

/// One relay request. Gen1 login is HTTP Basic; with `credentials` set
/// every request carries it, otherwise no `Authorization` header is sent.
/// A 401 reason says whether credentials were configured, so a lockout
/// is diagnosable from the WARN line alone.
async fn send_relay(
    http: &Client,
    url: String,
    label: String,
    credentials: Option<&ShellyCredentials>,
) -> Result<String, DeviceError> {
    let mut req = http.get(url).timeout(PER_DEVICE_TIMEOUT);
    if let Some(c) = credentials {
        req = req.basic_auth(&c.username, Some(&c.password));
    }
    match req.send().await {
        Ok(resp) if resp.status().is_success() => Ok(label),
        Ok(resp) if resp.status().as_u16() == 401 => Err(DeviceError {
            device: label,
            reason: if credentials.is_some() {
                "http 401 (auth rejected)".to_string()
            } else {
                "http 401 (no credentials configured)".to_string()
            },
        }),
        Ok(resp) => Err(DeviceError {
            device: label,
            reason: format!("http {}", resp.status().as_u16()),
        }),
        Err(err) if err.is_timeout() => Err(DeviceError {
            device: label,
            reason: "timeout".to_string(),
        }),
        Err(err) => Err(DeviceError {
            device: label,
            reason: format!("transport: {err}"),
        }),
    }
}

#[async_trait]
impl LightZone for ShellyZone {
    fn name(&self) -> &str {
        &self.name
    }

    async fn set(&self, cmd: LightCommand) -> ZoneOutcome {
        // Shelly Gen1 relays are binary on/off only. A colour/white/scene
        // command is politely refused with NO state change — we must not
        // toggle the relay as a side effect of an unsupported request.
        let on = match cmd {
            LightCommand::On => true,
            LightCommand::Off => false,
            LightCommand::Set(_) => return ZoneOutcome::Unsupported,
        };
        if self.devices.is_empty() {
            warn!(
                zone = self.name.as_str(),
                "shelly zone has zero devices — treating as failure"
            );
            return ZoneOutcome::AllFailed { errors: vec![] };
        }

        let mut tasks = JoinSet::new();
        for device in &self.devices {
            let http = self.http.clone();
            let device = device.clone();
            let credentials = self.credentials.clone();
            tasks.spawn(async move {
                send_relay(&http, device.url(on), device.label(), credentials.as_ref()).await
            });
        }

        let mut failures: Vec<DeviceError> = Vec::new();
        let mut successes = 0usize;
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok(Ok(_label)) => successes += 1,
                Ok(Err(err)) => failures.push(err),
                Err(join_err) => failures.push(DeviceError {
                    device: "unknown".into(),
                    reason: format!("join: {join_err}"),
                }),
            }
        }

        if successes == 0 {
            return ZoneOutcome::AllFailed { errors: failures };
        }
        if !failures.is_empty() {
            // Partial failure — log here so the warn line is co-located
            // with the per-device detail; the orchestrator still speaks
            // the success template.
            for f in &failures {
                warn!(
                    zone = self.name.as_str(),
                    device = f.device.as_str(),
                    reason = f.reason.as_str(),
                    "shelly partial failure within zone",
                );
            }
        }
        ZoneOutcome::Ok {
            partial_failures: failures,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn make_device(server: &MockServer, channel: u8) -> ShellyDevice {
        let uri = server.uri();
        // Server URI is like http://127.0.0.1:PORT — strip "http://" to
        // build a fake IP-style address for the test. wiremock binds to
        // localhost so the URL .ip() lookup works.
        let addr = uri.strip_prefix("http://").unwrap();
        let (ip_str, _port) = addr.split_once(':').unwrap();
        ShellyDevice {
            ip: ip_str.parse().unwrap(),
            channel,
            port: None,
        }
    }

    async fn mount_ok(server: &MockServer, channel: u8, turn: &str) {
        Mock::given(method("GET"))
            .and(path(format!("/relay/{channel}")))
            .and(query_param("turn", turn))
            .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
            .mount(server)
            .await;
    }

    async fn mount_fail(server: &MockServer, channel: u8, turn: &str, status: u16) {
        Mock::given(method("GET"))
            .and(path(format!("/relay/{channel}")))
            .and(query_param("turn", turn))
            .respond_with(ResponseTemplate::new(status))
            .mount(server)
            .await;
    }

    // wiremock binds to a random port; ShellyZone hard-codes port 80 in the
    // URL via `format!("http://{ip}/...")`. To exercise the real fan-out we
    // need to point at the mock server's actual host:port. Fold that into a
    // helper that overrides the URL composition by constructing the device
    // URL using the wiremock URI directly.
    struct TestZone {
        name: String,
        urls: Vec<(String, String)>, // (label, url-without-?turn)
        http: Client,
    }

    impl TestZone {
        async fn set(&self, on: bool) -> ZoneOutcome {
            let turn = if on { "on" } else { "off" };
            let mut tasks = JoinSet::new();
            for (label, base) in &self.urls {
                let url = format!("{base}?turn={turn}");
                let http = self.http.clone();
                let label = label.clone();
                tasks.spawn(async move {
                    let res = http.get(url).timeout(PER_DEVICE_TIMEOUT).send().await;
                    match res {
                        Ok(r) if r.status().is_success() => Ok(label),
                        Ok(r) => Err(DeviceError {
                            device: label,
                            reason: format!("http {}", r.status().as_u16()),
                        }),
                        Err(e) => Err(DeviceError {
                            device: label,
                            reason: format!("transport: {e}"),
                        }),
                    }
                });
            }
            let mut successes = 0usize;
            let mut failures = Vec::new();
            while let Some(joined) = tasks.join_next().await {
                match joined {
                    Ok(Ok(_)) => successes += 1,
                    Ok(Err(e)) => failures.push(e),
                    Err(j) => failures.push(DeviceError {
                        device: "?".into(),
                        reason: format!("join: {j}"),
                    }),
                }
            }
            if successes == 0 {
                ZoneOutcome::AllFailed { errors: failures }
            } else {
                ZoneOutcome::Ok {
                    partial_failures: failures,
                }
            }
        }
    }

    #[tokio::test]
    async fn all_succeed_is_ok_with_no_partials() {
        let a = MockServer::start().await;
        let b = MockServer::start().await;
        mount_ok(&a, 0, "on").await;
        mount_ok(&b, 0, "on").await;
        let zone = TestZone {
            name: "kitchen".into(),
            urls: vec![
                ("a".into(), format!("{}/relay/0", a.uri())),
                ("b".into(), format!("{}/relay/0", b.uri())),
            ],
            http: Client::new(),
        };
        match zone.set(true).await {
            ZoneOutcome::Ok { partial_failures } => assert!(partial_failures.is_empty()),
            other => panic!("expected Ok, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn one_fail_one_succeed_is_ok_with_partial() {
        let a = MockServer::start().await;
        let b = MockServer::start().await;
        mount_ok(&a, 0, "on").await;
        mount_fail(&b, 0, "on", 500).await;
        let zone = TestZone {
            name: "kitchen".into(),
            urls: vec![
                ("a".into(), format!("{}/relay/0", a.uri())),
                ("b".into(), format!("{}/relay/0", b.uri())),
            ],
            http: Client::new(),
        };
        match zone.set(true).await {
            ZoneOutcome::Ok { partial_failures } => {
                assert_eq!(partial_failures.len(), 1);
                assert!(partial_failures[0].reason.contains("500"));
            }
            other => panic!("expected Ok+partial, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn all_fail_is_all_failed() {
        let a = MockServer::start().await;
        let b = MockServer::start().await;
        mount_fail(&a, 0, "off", 500).await;
        mount_fail(&b, 0, "off", 500).await;
        let zone = TestZone {
            name: "kitchen".into(),
            urls: vec![
                ("a".into(), format!("{}/relay/0", a.uri())),
                ("b".into(), format!("{}/relay/0", b.uri())),
            ],
            http: Client::new(),
        };
        match zone.set(false).await {
            ZoneOutcome::AllFailed { errors } => assert_eq!(errors.len(), 2),
            other => panic!("expected AllFailed, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn zero_devices_is_all_failed() {
        let z = ShellyZone::new("empty".into(), vec![], Arc::new(Client::new()), None);
        match z.set(LightCommand::On).await {
            ZoneOutcome::AllFailed { errors } => assert!(errors.is_empty()),
            other => panic!("expected AllFailed, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn colour_command_is_unsupported_with_no_state_change() {
        use super::super::zone::{ColorTarget, LightState};
        // A colour command to a Shelly relay zone must be refused with
        // NO HTTP call (no relay toggle). The early return happens before
        // the fan-out, so the configured device IP is never contacted.
        let z = ShellyZone::new(
            "kitchen".into(),
            vec![ShellyDevice {
                ip: "192.168.2.197".parse().unwrap(),
                channel: 0,
                port: None,
            }],
            Arc::new(Client::new()),
            None,
        );
        let cmd = LightCommand::Set(LightState {
            color: Some(ColorTarget::Mirek(370)),
            brightness: Some(60),
            dynamic: false,
        });
        match z.set(cmd).await {
            ZoneOutcome::Unsupported => {}
            other => panic!("expected Unsupported (no relay change), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn on_off_still_toggles_the_relay() {
        // On/off is unaffected by the colour-refusal guard.
        let a = MockServer::start().await;
        mount_ok(&a, 0, "on").await;
        let zone = TestZone {
            name: "kitchen".into(),
            urls: vec![("a".into(), format!("{}/relay/0", a.uri()))],
            http: Client::new(),
        };
        match zone.set(true).await {
            ZoneOutcome::Ok { .. } => {}
            other => panic!("expected Ok, got {other:?}"),
        }
        assert_eq!(a.received_requests().await.unwrap().len(), 1);
    }

    /// A relay that only answers 200 with the exact Basic header for
    /// admin:s3cret, and 401 otherwise (Gen1 behaviour since 2026-07-23).
    async fn mount_auth_relay(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/relay/0"))
            .and(query_param("turn", "on"))
            .and(header("authorization", "Basic YWRtaW46czNjcmV0"))
            .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401))
            .mount(server)
            .await;
    }

    fn creds(password: &str) -> ShellyCredentials {
        ShellyCredentials {
            username: "admin".into(),
            password: password.into(),
        }
    }

    #[tokio::test]
    async fn send_relay_with_credentials_sends_basic_auth_and_succeeds() {
        let a = MockServer::start().await;
        mount_auth_relay(&a).await;
        let c = creds("s3cret");
        let res = send_relay(
            &Client::new(),
            format!("{}/relay/0?turn=on", a.uri()),
            "a".into(),
            Some(&c),
        )
        .await;
        assert_eq!(res.unwrap(), "a");
        let reqs = a.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(
            reqs[0].headers.get("authorization").unwrap(),
            "Basic YWRtaW46czNjcmV0"
        );
    }

    #[tokio::test]
    async fn send_relay_without_credentials_sends_no_header_and_reports_401() {
        let a = MockServer::start().await;
        mount_auth_relay(&a).await;
        let err = send_relay(
            &Client::new(),
            format!("{}/relay/0?turn=on", a.uri()),
            "a".into(),
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err.reason, "http 401 (no credentials configured)");
        let reqs = a.received_requests().await.unwrap();
        assert!(reqs[0].headers.get("authorization").is_none());
    }

    #[tokio::test]
    async fn send_relay_wrong_credentials_reports_auth_rejected() {
        let a = MockServer::start().await;
        mount_auth_relay(&a).await;
        let c = creds("wrong");
        let err = send_relay(
            &Client::new(),
            format!("{}/relay/0?turn=on", a.uri()),
            "a".into(),
            Some(&c),
        )
        .await
        .unwrap_err();
        assert_eq!(err.reason, "http 401 (auth rejected)");
    }

    #[tokio::test]
    async fn send_relay_other_status_reason_unchanged() {
        let a = MockServer::start().await;
        mount_fail(&a, 0, "on", 500).await;
        let c = creds("s3cret");
        let err = send_relay(
            &Client::new(),
            format!("{}/relay/0?turn=on", a.uri()),
            "a".into(),
            Some(&c),
        )
        .await
        .unwrap_err();
        assert_eq!(err.reason, "http 500");
    }

    fn mock_device(server: &MockServer) -> ShellyDevice {
        let addr = *server.address();
        ShellyDevice {
            ip: addr.ip(),
            channel: 0,
            port: Some(addr.port()),
        }
    }

    #[tokio::test]
    async fn zone_set_with_credentials_sends_basic_auth() {
        let a = MockServer::start().await;
        mount_auth_relay(&a).await;
        let z = ShellyZone::new(
            "kitchen".into(),
            vec![mock_device(&a)],
            Arc::new(Client::new()),
            Some(creds("s3cret")),
        );
        match z.set(LightCommand::On).await {
            ZoneOutcome::Ok { partial_failures } => assert!(partial_failures.is_empty()),
            other => panic!("expected Ok, got {other:?}"),
        }
        let reqs = a.received_requests().await.unwrap();
        assert_eq!(
            reqs[0].headers.get("authorization").unwrap(),
            "Basic YWRtaW46czNjcmV0"
        );
    }

    #[tokio::test]
    async fn zone_set_without_credentials_fails_with_401_reason() {
        let a = MockServer::start().await;
        mount_auth_relay(&a).await;
        let z = ShellyZone::new(
            "kitchen".into(),
            vec![mock_device(&a)],
            Arc::new(Client::new()),
            None,
        );
        match z.set(LightCommand::On).await {
            ZoneOutcome::AllFailed { errors } => {
                assert_eq!(errors.len(), 1);
                assert_eq!(errors[0].reason, "http 401 (no credentials configured)");
            }
            other => panic!("expected AllFailed, got {other:?}"),
        }
    }

    #[test]
    fn url_with_port_seam_includes_port() {
        let d = ShellyDevice {
            ip: "127.0.0.1".parse().unwrap(),
            channel: 0,
            port: Some(8080),
        };
        assert_eq!(d.url(true), "http://127.0.0.1:8080/relay/0?turn=on");
    }

    #[test]
    fn url_shapes_match_gen1() {
        let d = ShellyDevice {
            ip: "192.168.2.197".parse().unwrap(),
            channel: 0,
            port: None,
        };
        assert_eq!(d.url(true), "http://192.168.2.197/relay/0?turn=on");
        assert_eq!(d.url(false), "http://192.168.2.197/relay/0?turn=off");
    }
}
