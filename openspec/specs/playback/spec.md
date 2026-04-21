# playback Specification

## Purpose
TBD - created by archiving change laptop-playback-e2e. Update Purpose after archive.
## Requirements
### Requirement: Selectable playback target

The orchestrator SHALL support choosing where a resolved stream is played, via the `RADIOBOX_PLAYBACK_TARGET` environment variable with the values `local`, `vm`, or `dry_run`. Any other value MUST be rejected at config load.

#### Scenario: Default target preserves the Mac Studio VM flow
- **WHEN** `RADIOBOX_PLAYBACK_TARGET` is not set
- **AND** the orchestrator resolves a Tier 1 or Tier 2 stream
- **THEN** the orchestrator uses the `VmMpv` target (`ssh $VM_SSH mpv --no-video $url`)
- **AND** emits no warning about missing target configuration

#### Scenario: Local target plays on the dev host
- **WHEN** `RADIOBOX_PLAYBACK_TARGET=local`
- **AND** the orchestrator resolves a Tier 1 or Tier 2 stream
- **THEN** the orchestrator spawns `mpv --no-video <url>` on the local host
- **AND** the stream is audible on the host's default audio output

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

