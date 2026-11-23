//! spotify-degraded-stop: a second force-stop inside the orchestrator's
//! cooldown window must not rewrite the sentinel the host trigger watches.

use std::time::Duration;

use radiobox_orchestrator::forcestop::{ForceStopClient, ForceStopConfig, SignalOutcome};

#[tokio::test]
async fn repeated_stop_within_cooldown_does_not_rewrite_the_sentinel() {
    let dir = tempfile::TempDir::new().unwrap();
    let sentinel = dir.path().join("reclaim/forcestop.request");
    let client = ForceStopClient::new(ForceStopConfig {
        enabled: true,
        sentinel_path: sentinel.clone(),
        cooldown: Duration::from_secs(3600),
    });

    assert_eq!(client.signal().await.unwrap(), SignalOutcome::Signalled);
    assert!(sentinel.exists(), "first stop must write the sentinel");

    // The host oneshot consumes the sentinel after acting on it.
    std::fs::remove_file(&sentinel).unwrap();

    let again = client.signal().await.unwrap();
    assert_eq!(again, SignalOutcome::Cooldown);
    assert!(
        !sentinel.exists(),
        "a stop within the cooldown must not rewrite the sentinel"
    );
}
