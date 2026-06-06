## Why

The shipped `light-control` MVP does one thing: binary on/off on two zones (kitchen Shelly, balcony Hue). Four pieces of follow-up work have accumulated in `.scratch/` that all touch the same skill and Hue surfaces — colour/scene control, exposing the rest of the house's Hue rooms, surviving a Hue bridge that is unreachable at boot, and making the hand-tooled Hue app_key survive a Pi reinstall. Bundling them into one change avoids editing the `LightZone` trait, the routing regex, and the Hue provisioning path four separate times. This is Phase 2 work, orchestrator-only (no content tiers); Hue/Shelly calls stay on the LAN.

## What Changes

- **Colour / white / scene control on Hue zones.** A free-form `<description>` after "set the <zone> lights to …" resolves into a target Hue state across three categories:
  - **Named colours** (W3C/CSS dictionary) → fixed sRGB hex → Hue CIE `xy`, default brightness 50% with per-colour perceived-intensity adjustment.
  - **White spectrum** (e.g. "candlelight", "moonlight") → `color_temperature` (mirek) + brightness.
  - **Atmospheric / scene** (e.g. "dim evening", "party mode") → preset combining mirek/xy + brightness (party mode = dynamic loop).
  - Verbosity and conflict handling: trim fluff to canonical slots; on conflict the noun/colour wins over the adjective.
  - The LLM classifies the description and extracts slots; deterministic tables resolve the actual xy/mirek/preset values (the model never invents a colour value).
  - A colour/scene command **implies on** (single PUT carries `on` + colour + dimming).
  - Confirmation uses a fixed spoken syntax: `"Setting the {zone} lights to {canonical-description}."`
- **Polite refusal on non-colour backends.** A colour/scene command targeting a Shelly zone leaves the zone untouched and speaks that it can't change colour. On/off on Shelly is unchanged.
- **Expand to all Hue rooms.** Every Hue room/zone the operator wants becomes voice-addressable via per-zone YAML (explicit-per-zone stays the default, not auto-discovery), with spoken aliases and lowercase canonical names. A `make list-hue-zones` helper emits a paste-ready YAML skeleton from the bridge's discovery table.
- **Degrade-on-boot when the Hue bridge is unreachable with no cache.** **BREAKING** (spec behaviour): the orchestrator no longer aborts startup when a Hue app_key is present but the bridge is unreachable and no groups cache exists — it skips Hue zones, logs a warning, boots degraded, and re-discovers when the bridge returns. Genuinely-fatal cases (malformed config, ambiguous name, 4xx auth) stay fatal.
- **Hue app_key lifecycle.** The app_key moves into SOPS and is rendered to the Pi by Ansible so a Pi reinstall brings Hue up with no manual scp; a `make rotate-hue` flow re-pairs and updates the SOPS entry; a runbook documents the recovery recipe.

## Capabilities

### New Capabilities
<!-- none — all behaviour extends the existing light-control capability -->

### Modified Capabilities
- `light-control`: colour/white/scene state replaces "binary on/off is the only supported state"; colour-on-Shelly polite refusal; colour-implies-on; new spoken-confirmation syntax for colour/scene; all-rooms zone configuration; degrade (not abort) on Hue-unreachable-with-no-cache at boot.
- `pi-deployment`: Hue app_key is provisioned from SOPS via Ansible (rendered to the mount path on deploy) rather than hand-installed; re-pair/rotate tooling.

## Impact

- **Code**: `crates/radiobox-orchestrator/src/skills/control_lights/` — `zone.rs` (`LightZone` trait widened beyond `set(on: bool)`), `hue.rs` (PUT body carries colour/mirek/dimming; degrade path), `shelly.rs` (refuse colour), `config.rs`/`mod.rs` (N-zone config, boot degrade); new colour-resolution module (W3C table + sRGB→xy, mirek table, scene presets); the verbosity/conflict parser.
- **Routing / LLM**: `crates/radiobox-common/src/skill_prompts.rs` tool-arg gains a `description`/`brightness` slot; routing claim regex must fire on colour/scene-only phrasings.
- **Deploy**: `deploy/ansible/` lights provisioning + SOPS inventory entry; `make list-hue-zones`, `make rotate-hue`; `docs/runbooks/hue-rekey.md`.
- **Tests**: unit tests for colour resolution + parser; degrade-on-boot test; existing on/off + multi-device fan-out behaviour preserved.
- **Targets**: orchestrator on Mac Studio / dev VM; Hue bridge + Shelly relays on the Pi's LAN. No VPN, no content tiers.
