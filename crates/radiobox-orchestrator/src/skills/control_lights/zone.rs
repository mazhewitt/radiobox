//! `LightZone` trait + command/outcome types used by both backends.
//!
//! The trait carries a [`LightCommand`] — on/off, or a rich `Set` carrying
//! an optional colour target (CIE `xy` or colour-temperature `mirek`),
//! brightness, and a `dynamic` flag (the "party mode" colour loop). A
//! colour command always implies the zone is turned on. Backends declare
//! what they can do: a colour-incapable backend (Shelly relay) reports
//! [`ZoneOutcome::Unsupported`] with no state change so the orchestrator
//! can politely refuse.

use async_trait::async_trait;

/// What the user wants a zone to do. `On`/`Off` are the binary verbs;
/// `Set` carries a resolved rich state (colour/white/scene + brightness)
/// and always implies the zone is switched on in the same operation.
#[derive(Debug, Clone, PartialEq)]
pub enum LightCommand {
    On,
    Off,
    Set(LightState),
}

/// Resolved rich target state for a colour/white/scene command. Produced
/// deterministically by the `colour` resolver — the language model never
/// fills these fields. `None` fields are simply omitted from the backend
/// request (the bridge keeps its current value for them).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LightState {
    /// Either a CIE `xy` colour or a colour-temperature `mirek`. `None`
    /// for a brightness-only command.
    pub color: Option<ColorTarget>,
    /// Brightness percentage `0..=100`. `None` leaves the bridge's current
    /// brightness untouched.
    pub brightness: Option<u8>,
    /// True for a dynamic scene (e.g. "party mode" colour loop) — the
    /// backend should request a transition/effect rather than a single
    /// static colour where it can.
    pub dynamic: bool,
}

/// A resolved colour target. Exactly one of the two domains — an `xy`
/// chromaticity (named colours) or a `mirek` reciprocal colour temperature
/// (white-tone descriptions).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColorTarget {
    /// CIE 1931 `xy` chromaticity in the Hue-documented gamut.
    Xy { x: f64, y: f64 },
    /// Reciprocal megakelvin colour temperature (≈153 cool … ≈500 warm).
    Mirek(u16),
}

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
    /// The backend cannot satisfy this command (e.g. a colour/scene
    /// command sent to a Shelly relay zone). The backend makes NO state
    /// change — it does not turn the zone on or off as a side effect —
    /// and the orchestrator speaks a polite refusal.
    Unsupported,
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

    /// Dispatch a command. Per the spec: multi-device zones fan out
    /// concurrently and fold into a single `ZoneOutcome`. A backend that
    /// cannot satisfy a colour/scene command returns
    /// [`ZoneOutcome::Unsupported`] without changing any device state.
    async fn set(&self, cmd: LightCommand) -> ZoneOutcome;
}
