## Why

The kitchen is a hands-busy fixed install where the user already reaches for voice to control audio. The same Pi already mediates Spotify, BBC, timers, weather, and waste collection — but lighting (already on Shelly relays for kitchen fixtures, Hue for the balcony) still requires a phone or wall switch. This is a natural depth-in-scope extension of the existing voice surface, not a step toward generic home control.

## What Changes

- New `control_lights` skill registered in the orchestrator skill registry, claiming utterances via regex and also exposed as an aggregator tool (mirrors the Spotify pattern, so ASR-degraded turns still route correctly).
- New `LightZone` trait with two backends:
  - `ShellyZone`: local LAN HTTP RPC (Shelly Gen2 `/rpc/Switch.Set`), supports multi-device zones (fans out concurrently to N devices).
  - `HueZone`: local Hue Bridge REST API (`PUT /clip/v2/resource/grouped_light/<id>`), one PUT per zone. Hue groups are referenced by the **name** the user typed into the Hue app — the orchestrator resolves names to UUIDs via Bridge discovery at startup and caches the map.
- Zone configuration in YAML alongside other orchestrator config:
  - Shelly zones: explicit IPs + channels per device.
  - Hue zones: name (matches the Hue app's room/zone name) + optional spoken aliases. No group UUIDs in config — they're discovered.
- Hue app_key stored as a JSON file at a configurable path (mirrors the Spotify token pattern: `RADIOBOX_HUE_APP_KEY_PATH`, defaults under `/var/lib/radiobox/`).
- New one-shot binary `radiobox-hue-pair` (and a `make pair-hue` target) that discovers the bridge, prompts the user to press the link button, and persists the minted app_key.
- Live Piper TTS confirmation on every successful command: `"{zone} lights {state}"` (e.g. `"kitchen lights on"`). On full failure: `"{zone} lights aren't responding"`. Partial success (≥1 of N devices succeeded) is treated as success, with the partial failure logged for observability.
- MVP zones: `kitchen` (Shelly, 2 devices — under-counter `192.168.2.197` and ceiling `192.168.2.38`) and `balcony` (Hue, resolved by name against the Bridge).
- Picker corpus rows for `control_lights` added to `picker_aug.csv` so degraded-ASR turns still route correctly.

Explicitly **out of scope** for this change (deferred to a future v2 change):

- Dimming, brightness percent, colour, colour temperature.
- Scenes ("movie mode", "dinner").
- State queries ("are the kitchen lights on").
- Additional rooms beyond kitchen + balcony.
- Default-zone behaviour for utterances with no named zone ("turn off the lights").
- Sub-zone addressing (e.g. "kitchen ceiling off" leaving under-counter alone).
- Home Assistant or any middle-layer integration.

## Capabilities

### New Capabilities

- `light-control`: voice control of lighting zones, with backend-agnostic on/off semantics, spoken success/failure confirmation, and multi-device fan-out within a zone.

### Modified Capabilities

- `skill-routing`: register `control_lights` as a regex-claiming skill (priority adjacent to `spotify` / `timer`) and also as an aggregator tool for ASR-degraded fallback.
- `spoken-response`: add the new TTS templates (success and full-failure) to the Piper synthesis surface.

## Impact

- **Code**: new `crates/radiobox-orchestrator/src/skills/control_lights/` module (skill, trait, Shelly + Hue backends, regex claim); new `crates/radiobox-orchestrator/src/bin/hue_pair.rs`; updates to `skills/registry.rs`, `skills/picker.rs` (corpus rows), and `config.rs` (zone config + Hue app_key path).
- **Deployment**: orchestrator container needs read access to the Hue app_key file (mount mirrors the Spotify token mount); zone config lives in the existing orchestrator config surface, propagated via Ansible group vars for the Pi (and the UTM dev mirror).
- **Network**: outbound HTTP from the orchestrator to LAN IPs (Shelly relays, Hue Bridge). No new VPN routing — these are local, **not** routed via gluetun.
- **Phase**: Phase 3 (on-VM containers) — slots into the existing Quadlet stack; no new container.
- **Tiers**: none — this is a local LAN control plane, not a content tier.
- **Dependencies**: adds `reqwest` JSON calls to two new local APIs; no new crate dependencies expected (reqwest already in tree).
- **External hardware setup**: one-time Hue bridge button-press pairing; Shelly devices assumed already on stable LAN IPs (existing kitchen install).
