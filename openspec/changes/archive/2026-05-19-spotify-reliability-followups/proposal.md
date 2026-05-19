## Why

Three follow-up reliability issues surfaced during the 2026-05-17 Spotify Web API re-auth on the kitchen Pi (see `.scratch/spotify-pi-oauth-revoked` and `.scratch/spotify-select-radiobox-device-on-play-start`). Each is small and independently shippable, but they share the same code surface (Spotify client + bootstrap + deploy) and the same operational pain (re-auth gotchas plus device drift in a multi-device household), so bundling avoids three separate touches of the same files.

This is Phase 3 work, targeting the Pi 5 satellite and UTM dev mirror — both deploy targets run the same orchestrator code and `make spotify-auth` flow.

## What Changes

- **Always-transfer on Spotify play**: drop the `is_active`-skips-transfer optimisation in `SpotifyClient::play_context_or_uris`. Every `play_spotify` invocation SHALL issue `PUT /v1/me/player` against the resolved Radiobox device id (with `play: false`) before `PUT /v1/me/player/play`, regardless of the device list's reported `is_active`. Removes the failure mode where Connect drift parks playback on the user's phone while Spotify still reports the Pi as the active device. (Cost: one extra Web API round-trip per play.)
- **`make spotify-auth` delivery to the Pi works without manual `sudo install`**: the Makefile target SHALL land the token at `/var/lib/radiobox/spotify-token.json` (mode `0600`, orchestrator-UID owned) without the operator needing to fall back to `scp /tmp + ssh sudo install`. Target dir is `root:root 700`, which today blocks the inline `scp` half of `make spotify-auth`.
- **Suppress the false-positive boot warning when a real token is present**: the orchestrator's aggregator-init Spotify probe (the dummy `/tmp/__radiobox_aggregate_dummy_spotify_token` path) SHALL NOT emit `WARN spotify: SpotifyClient degraded` when the real token file at `/var/lib/radiobox/spotify-token.json` exists and is loadable. The probe today fires the warning on every boot regardless of token health, masking real degradation. Skip the probe in that case, or drop its log line to DEBUG.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `spotify-playback`: changes the "Spotify Connect device is addressed by name on every play" requirement (drop the `is_active` skip, always transfer); adds an acceptance criterion to the PKCE bootstrap requirement covering token delivery to the Pi without manual privilege escalation; clarifies the boot-validation requirement so the dummy-probe degraded warning is suppressed when a real token is in place.

## Impact

- **Code**: `crates/radiobox-orchestrator/src/spotify/mod.rs` (`play_context_or_uris` — drop `is_active` branch); orchestrator aggregator-init probe path (suppress dummy-token warning when real token present); existing `play_context_skips_transfer_when_active` test inverts to assert always-transfer.
- **Deploy**: `Makefile` `spotify-auth` target — replace direct `scp <target>:/var/lib/radiobox/spotify/spotify-token.json` with `scp /tmp/...` + `ssh sudo install -o root -g root -m 600 ...` (or the equivalent shape the operator confirms).
- **Specs**: `spotify-playback` (modified).
- **Operational**: no breaking change for users. One extra Web API round-trip per Spotify play (≤ ~100 ms on the warm path). `make spotify-auth` becomes single-command on the Pi. Boot log noise drops by one false-positive WARN.
- **Out of scope**: query-extraction misfires (gated on telemetry — see `.scratch/spotify-query-extraction-misfires`), cold-first-play latency instrumentation (gated on data — see `.scratch/spotify-cold-first-play-latency`), single-track playback, cross-provider queue (deferred — see `.scratch/spotify-deferred-followups`).
