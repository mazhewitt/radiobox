//! `LightZone` trait + outcome types used by both backends.
//!
//! The trait deliberately stays at on/off — per the change's design call,
//! richer states (brightness, scene, colour) are out of scope for MVP. A
//! future change can grow the trait without touching the skill / regex /
//! confirmation surfaces, since those only ever speak "on"/"off".

use async_trait::async_trait;

/// One per-device error captured during a zone fan-out. Carried by
/// `ZoneOutcome::AllFailed` and by the partial-failure warn log on a
/// successful zone outcome.
#[derive(Debug, Clone)]
pub struct DeviceError {
    /// Human-readable device identifier (Shelly: `ip` or `ip#channel`; Hue:
    /// the group name). Goes into the warn log; never surfaced to TTS.
    pub device: String,
    /// Short reason string — HTTP status, "timeout", or error type. Goes
    /// into the warn log.
    pub reason: String,
}

/// What a zone-level command resolves to. Mirrors the spec's policy: a
/// multi-device zone succeeds iff at least one device succeeded; partial
/// failures are logged but presented as success. Total failure (every
/// device errored or timed out) becomes the `"aren't responding"` ack.
#[derive(Debug, Clone)]
pub enum ZoneOutcome {
    /// At least one device in the zone succeeded. `partial_failures` is
    /// non-empty when N > 1 and some devices failed — the orchestrator
    /// emits a warn log naming those devices but speaks the success
    /// template.
    Ok { partial_failures: Vec<DeviceError> },
    /// Every device in the zone errored or timed out — the orchestrator
    /// speaks the failure template.
    AllFailed { errors: Vec<DeviceError> },
}

/// One zone the orchestrator can address by voice. Implemented by
/// `ShellyZone` (LAN HTTP) and `HueZone` (Bridge REST v2). The trait stays
/// minimal — backends differ in everything except this single verb.
#[async_trait]
pub trait LightZone: Send + Sync {
    /// Canonical zone name as configured (`kitchen`, `balcony`, ...). The
    /// orchestrator speaks this name back to the user, not the alias they
    /// uttered.
    fn name(&self) -> &str;

    /// Dispatch the on/off command. Per the spec: multi-device zones fan
    /// out concurrently and fold into a single `ZoneOutcome`.
    async fn set(&self, on: bool) -> ZoneOutcome;
}
