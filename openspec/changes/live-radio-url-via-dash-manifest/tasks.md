## 1. Validation environment (laptop)

- [x] 1.1 Bring up a laptop-hosted Ubuntu 24.04 Multipass VM using the scripts in `deploy/vm/` and confirm `vm-service`, NordVPN (UK), and the Playwright browser all come up per `deploy/vm/smoke-test.sh`. Record any deltas from `deploy/vm/VM-REQUIREMENTS.md` that the laptop host surfaces so future rebuilds stay reproducible.
- [x] 1.2 Using the laptop VM's SOCKS tunnel under UK VPN, probe candidate BBC live-radio DASH manifest URLs for `bbc_radio_fourfm` (and at least one other station from `radiobox-common::stations`). Identify the exact URL pattern that HEADs 200 and plays end-to-end through mpv.
- [x] 1.3 Record the proven DASH URL pattern in the "Open Questions" section of `design.md` (marking the blocking question resolved) so the orchestrator work has a concrete target.

## 2. Orchestrator live-radio resolution (laptop)

- [x] 2.1 Change the URL pattern emitted by `tier2_api::resolve_live_radio` in `crates/radiobox-orchestrator/src/tier2_api.rs` from the current HLS manifest (`…/hls/uk/sbr_high/ak/{station_id}.m3u8`) to the deterministic BBC DASH manifest pattern pinned in Task 1.3. The helper stays a pure URL builder keyed by the canonical station ID; no MediaSelector call is introduced.
- [x] 2.2 Keep the live-radio response shape unchanged (`ContentType::LiveRadio`, `Tier::BbcApi`, title, stream URL) and preserve the current unknown-station error text from `crates/radiobox-orchestrator/src/resolve.rs`.
- [x] 2.3 Move the `check_vm_health` call in `crates/radiobox-orchestrator/src/resolve.rs::resolve_live_radio` from before the Tier 2 attempt into the Tier 3 fallback branch, so the successful DASH path no longer incurs a vm-service RTT per request. Behavior on the happy path is unchanged; only the ordering/latency changes.
- [x] 2.4 Ensure the Tier 3 browser fallback still handles live-radio requests when the deterministic URL cannot be built.

## 3. Orchestrator unit tests (laptop)

- [x] 3.1 Update `crates/radiobox-orchestrator/tests/level2_tier2_live.rs` to assert the DASH URL shape for `bbc_radio_fourfm` and at least one other canonical station from `radiobox-common::stations`, replacing the current `.m3u8` assertion.
- [x] 3.2 Add a regression case that proves live-radio resolution still succeeds when SOCKS is unset or vm-service health is unavailable (i.e. the Tier 2 path returns without probing vm-service health).
- [x] 3.3 Remove the existing HLS-pattern expectations from the Tier 2 live tests so they describe only the new DASH contract.

## 4. End-to-end live-radio regression (laptop + laptop-vm)

- [x] 4.1 Update `crates/radiobox-orchestrator/tests/level4_e2e.rs` snapshots or live-pipeline assertions so `play-radio-4.wav` exercises the new live-radio path and still reaches a streamable URL.
- [x] 4.2 Add a focused check that the derived DASH URL HEADs successfully through the SOCKS+UK path provided by the laptop VM.
- [x] 4.3 Verify the browser fallback path still works when deterministic live-radio derivation is forced to fail.

## 5. Validation and close-out (laptop + laptop-vm)

- [x] 5.1 Run the focused orchestrator test slice covering `level2_tier2_live` and `level4_e2e`.
- [x] 5.2 Run `RADIOBOX_PLAYBACK_TARGET=local radiobox play radio4` against the laptop VM's SOCKS tunnel and confirm the resolved DASH URL is playable from the host.
- [x] 5.3 Record any station-specific URL pattern notes discovered during validation so follow-up changes can reuse the same deterministic path.
