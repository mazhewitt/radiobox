# playback Specification

## Purpose
TBD - created by archiving change laptop-playback-e2e. Update Purpose after archive.
## Requirements
### Requirement: Selectable playback target

The orchestrator SHALL support choosing where a resolved stream is played, via the `RADIOBOX_PLAYBACK_TARGET` environment variable with the values `local`, `vm`, or `dry_run`. Any other value MUST be rejected at config load.

The orchestrator container's default env file (`/etc/radiobox/orchestrator.env`) SHALL set `RADIOBOX_PLAYBACK_TARGET=dry_run`. The `local` target is documented as unreachable from the orchestrator container (it requires a host-local mpv and host-local SOCKS proxy that the container does not have); operators who want audible dev playback SHALL use `RADIOBOX_PLAYBACK_TARGET=vm` to drive the VM's mpv via the existing `VmMpv` path.

#### Scenario: Container default target preserves dev iteration without audio

- **WHEN** the orchestrator container starts with the canonical env file (no operator override)
- **THEN** `RADIOBOX_PLAYBACK_TARGET` resolves to `dry_run`
- **AND** the orchestrator HEAD-checks resolved URLs and reports success without invoking mpv
- **AND** `/health` reports the active playback target in its response body

#### Scenario: Operator opts into VM mpv for audible playback

- **WHEN** an operator sets `RADIOBOX_PLAYBACK_TARGET=vm` in `/etc/radiobox/orchestrator.env` and restarts `radiobox-orchestrator.service`
- **AND** the orchestrator resolves a Tier 1 or Tier 2 stream
- **THEN** the orchestrator uses the `VmMpv` target to play the stream on the VM's ALSA sink
- **AND** emits no warning about missing target configuration

#### Scenario: Local target is rejected from inside the container

- **WHEN** the orchestrator container starts with `RADIOBOX_PLAYBACK_TARGET=local`
- **THEN** `Config::from_env` either rejects the combination at startup with a clear error pointing the operator at `dry_run` or `vm`
- **OR** accepts the value but `LocalMpv` invocations fail with a remedial message naming `mpv` not on `$PATH` or the SOCKS proxy not reachable

#### Scenario: Dry-run target never plays audio

- **WHEN** `RADIOBOX_PLAYBACK_TARGET=dry_run`
- **AND** the orchestrator resolves a Tier 1 or Tier 2 stream
- **THEN** the orchestrator performs a `HEAD` request against the stream URL
- **AND** returns success if the response is 200, 206, 301, or 302
- **AND** returns success for 403 **only** when a SOCKS proxy is configured (indicating UK geo-gating that `LocalMpv` would proxy through)
- **AND** never invokes mpv

#### Scenario: Unknown target value is rejected

- **WHEN** `RADIOBOX_PLAYBACK_TARGET` is set to a value other than `local`, `vm`, or `dry_run`
- **THEN** `Config::from_env` returns an error naming the valid values

#### Scenario: Laptop CLI does not select a playback target

- **WHEN** the laptop CLI invokes `radiobox play radio4` against a remote orchestrator
- **THEN** the laptop CLI does not read or honour `RADIOBOX_PLAYBACK_TARGET` from the laptop's environment
- **AND** the playback target used is the orchestrator container's configured target
- **AND** the response surfaces the active target so the operator knows whether audio was produced

### Requirement: Local mpv target proxies UK-geo content through SOCKS when required

The `LocalMpv` target SHALL decide per-URL whether to route through the `SOCKS_PROXY` tunnel based on a HEAD pre-flight, and pass `--http-proxy=<socks>` to mpv whenever direct access is not successful.

#### Scenario: URL is reachable directly
- **WHEN** the target is `LocalMpv`
- **AND** a HEAD on the resolved URL returns 2xx or 3xx without a proxy
- **THEN** the orchestrator spawns `mpv --no-video <url>` with no proxy flags

#### Scenario: URL is not reachable directly and SOCKS proxy is available
- **WHEN** the target is `LocalMpv`
- **AND** a direct HEAD on the resolved URL returns a non-2xx/3xx status
- **AND** `SOCKS_PROXY` is set
- **THEN** the orchestrator spawns `mpv --no-video --http-proxy=$SOCKS_PROXY <url>`

#### Scenario: URL is not reachable directly and SOCKS proxy is not available
- **WHEN** the target is `LocalMpv`
- **AND** a direct HEAD on the resolved URL returns a non-2xx/3xx status
- **AND** `SOCKS_PROXY` is not set
- **THEN** the orchestrator returns an error naming the URL and suggesting `SOCKS_PROXY=socks5://localhost:1080` with a hint about the SSH tunnel

### Requirement: Local mpv target verifies mpv is installed

The `LocalMpv` target SHALL verify that `mpv` is on `$PATH` before attempting playback, and fail with a remedial message if it is not.

#### Scenario: mpv is not installed
- **WHEN** the target is `LocalMpv`
- **AND** `mpv` is not found on `$PATH`
- **THEN** the orchestrator returns an error suggesting `brew install mpv` on macOS or `apt-get install mpv` on Debian
- **AND** does not attempt to spawn a process

#### Scenario: mpv is installed
- **WHEN** the target is `LocalMpv`
- **AND** `mpv --version` exits zero
- **THEN** the orchestrator proceeds to spawn playback

### Requirement: Pipeline regression test gates CI

The repository SHALL include an integration test at `crates/radiobox-orchestrator/tests/level4_e2e.rs` that exercises the WAV → intent → resolve → playback pipeline against the `DryRun` target for a curated golden set of WAV files drawn from `sounds/`. This test MUST run in CI and MUST fail the build on a regression.

#### Scenario: Offline CI run against stubbed fixtures
- **WHEN** `cargo test -p radiobox-orchestrator --test level4_e2e` is invoked without `--features live-pipeline`
- **THEN** the test runs without network, without Ollama, and without the VM, using on-disk snapshots for voice-model and MediaSelector responses
- **AND** asserts the expected `(tool, entity)` pair for each golden WAV
- **AND** asserts a non-empty stream URL for cases that resolve to a stream
- **AND** asserts an error path (no tool call) for the refusal case

#### Scenario: Live developer run against real endpoints
- **WHEN** `cargo test -p radiobox-orchestrator --test level4_e2e --features live-pipeline` is invoked
- **AND** Ollama is running locally and `SOCKS_PROXY` is configured
- **THEN** the test uses the real voice model and the real MediaSelector API
- **AND** performs a live HEAD against each resolved stream URL
- **AND** asserts the same `(tool, entity)` and URL-present invariants as the offline run

#### Scenario: Regression fails loudly
- **WHEN** any golden WAV no longer resolves to its expected `(tool, entity)` pair
- **OR** a resolved URL's HEAD returns an unexpected status under `DryRun`
- **THEN** the test fails with the offending WAV, the actual vs expected tool/entity, and the URL status

### Requirement: Laptop dev VM playback is audible without a host-audio relay
The canonical macOS laptop development path SHALL support audible VM-side playback from the laptop speaker when the orchestrator uses the `vm` playback target. The VM SHALL expose a guest-local audio backend to the playback process running inside the guest, and the path SHALL NOT depend on a TCP-forwarded audio server, a host-local mpv process, or any other host-side playback shim. The same guest-local audio backend SHALL be consumable by the `bbc`-resident playback process or container used for UK-routed playback, so Tier 3 exclusives can be exercised in the laptop dev environment without leaving the target topology.

#### Scenario: VM playback is audible on the laptop speaker
- **WHEN** an operator runs `radiobox play radio4` with `RADIOBOX_PLAYBACK_TARGET=vm` against the canonical Lima-managed laptop guest
- **THEN** the VM-side playback process starts successfully
- **AND** audible output is produced on the laptop speaker via the guest-local audio backend
- **AND** no TCP audio tunnel or separate host-local playback process is required

#### Scenario: BBC-routed playback uses the same guest-local audio backend
- **WHEN** the laptop dev environment plays content that must be consumed from the `bbc` network namespace
- **THEN** the playback process or container inside `bbc` uses the same guest-local audio backend as other VM-side playback
- **AND** audible output is produced on the laptop speaker without bypassing the `bbc` namespace

#### Scenario: Verification fails loudly when the guest audio backend is missing
- **WHEN** provisioning or verification runs against the canonical Lima-managed laptop guest
- **AND** the guest has no usable local audio backend for VM-side playback
- **THEN** the verification step exits non-zero
- **AND** the failure message names the missing guest audio prerequisite
- **AND** the workflow does not silently fall back to a TCP audio relay

