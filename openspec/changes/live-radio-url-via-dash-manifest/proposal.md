## Why

Tier 2 live-radio resolution already derives a deterministic HLS manifest URL from the canonical station ID (`…/hls/uk/sbr_high/ak/{station_id}.m3u8`), and that is what `radiobox play radio4` uses today — no MediaSelector call is involved on the live path. However, the BBC web player plays live stations from a DASH manifest URL, not that HLS host, and the DASH path is the one proven to play back reliably under the SOCKS+UK setup. In Phase 2 of the current roadmap, aligning Tier 2 on the same DASH pattern the web player uses removes a known source of playback brittleness on the daily-driver radio path.

A secondary issue on the same code path: `resolve_live_radio` in `resolve.rs` calls `check_vm_health` up front on every request, even when the deterministic URL path succeeds and never needs the browser fallback. That adds an avoidable RTT to the happy path.

## What Changes

- Switch the live-radio Tier 2 URL builder from the deterministic HLS pattern to a deterministic DASH manifest pattern, keyed by the same canonical BBC station ID.
- Leave MediaSelector use for on-demand programmes unchanged (it was never on the live path).
- Keep the station-name-to-station-ID mapping as the input contract for live radio playback.
- Move the vm-service health probe in `resolve.rs` into the Tier 3 fallback branch so it does not add latency to the Tier 2 happy path.
- Add regression coverage for the live-radio DASH URL derivation and the end-to-end play-radio4 path.

## Capabilities

### New Capabilities

- None.

### Modified Capabilities

- `content-resolution`: live radio should resolve to a deterministic streamable URL without depending on MediaSelector, while preserving the existing tier ordering for other content types.
- `live-radio`: playing a named live station should use the DASH-based live-radio URL path instead of the current MediaSelector/HLS path, with existing station aliases still resolving to the same canonical BBC ID.

## Impact

- Rust orchestrator Tier 2 resolution code in `crates/radiobox-orchestrator/src/tier2_api.rs`.
- Live-radio and content-resolution contract tests in `crates/radiobox-orchestrator/tests/`.
- Station mapping in `crates/radiobox-common/src/stations.rs` remains the source of truth for live station IDs.
- Daily-driver playback behavior for `radiobox play radio4` on the laptop and the VM.