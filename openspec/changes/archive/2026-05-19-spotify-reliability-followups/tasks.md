## 1. Always-transfer on Spotify play (mac-studio)

- [x] 1.1 Update the existing `play_context_skips_transfer_when_active` wiremock test in `crates/radiobox-orchestrator/src/spotify/` to assert the *new* always-transfer shape: rename to `play_context_always_transfers`, expect `PUT /v1/me/player` (with `{ device_ids: [...], play: false }`) followed by `PUT /v1/me/player/play`, regardless of `is_active`. Run the test; confirm it fails red against the current code.
- [x] 1.2 In `crates/radiobox-orchestrator/src/spotify/mod.rs::play_context`, drop the `if !device.is_active { ... }` guard so the transfer body always issues. Re-run the test from 1.1; confirm green.
- [x] 1.3 Add a wiremock scenario covering "Radiobox is already active + new play call" — expect the transfer call still fires with `play: false`, and the play call follows. Confirm green.
- [x] 1.4 Update the docstring on `play_context` to remove the "active-device skip" optimisation note and reference the always-transfer rationale (`.scratch/spotify-select-radiobox-device-on-play-start/`).
- [x] 1.5 Run the full `cargo test -p radiobox-orchestrator -- --skip ignored` suite; confirm no other tests regress on the changed shape.

## 2. `make spotify-auth` PI_HOST delivers in one command (mac-studio)

- [x] 2.1 Add a Rust integration test (or unit-shape test) around `scp_to_pi` in `crates/radiobox-orchestrator/src/bin/spotify_auth.rs` that asserts the command shape: a `scp` to a `/tmp/`-prefixed path followed by `ssh <target> sudo install -o root -g root -m 600 <staged> /var/lib/radiobox/spotify/spotify-token.json` followed by `ssh <target> rm -f <staged>`. (Use a command-recorder/mock shape rather than hitting a real Pi.) Confirm red.
- [x] 2.2 Rewrite `scp_to_pi` to use the staged-then-install shape: `scp <local> <target>:/tmp/radiobox-spotify-token.<unique>.json` → `ssh <target> sudo install -o root -g root -m 600 <staged> /var/lib/radiobox/spotify/spotify-token.json` → `ssh <target> rm -f <staged>`. Bail with a step-identifying diagnostic on any non-zero exit (`scp` vs `sudo install` vs `rm`). Re-run the test from 2.1; confirm green.
- [x] 2.3 Update the module-level doc-comment at the top of `crates/radiobox-orchestrator/src/bin/spotify_auth.rs` to describe the new staged delivery shape and the passwordless-sudo precondition.
- [x] 2.4 Update the operator-visible printed guidance (the post-PKCE "next steps" text when `--pi-host` is *not* set) to match the new manual recipe (`scp ... /tmp/ ; ssh ... sudo install ...`).
- [x] 2.5 Run `cargo build -p radiobox-orchestrator --bin spotify-auth`; confirm clean.

## 3. Suppress aggregator-init dummy SpotifyClient warning (mac-studio)

- [x] 3.1 In `crates/radiobox-orchestrator/src/spotify/mod.rs`, add a new constructor `SpotifyClient::for_prompt_assembly()` (or `::stub_for_aggregator()`) that returns a client suitable for `system_prompt_fragment` / `tool_subset` calls only. The stub SHALL NOT schedule a boot-time refresh and SHALL NOT emit `WARN SpotifyClient degraded` on construction.
- [x] 3.2 Add a unit test that constructs the stub via the new constructor and asserts no `WARN`-level log line is emitted (use `tracing_test` or capture via `tracing-subscriber`'s test harness). Confirm red against current `from_token_file` shape; confirm green after wiring the new constructor.
- [x] 3.3 In `crates/radiobox-orchestrator/src/skills/mod.rs::build_llm_aggregate`, replace the `SpotifyClient::from_token_file(std::env::temp_dir().join("__radiobox_aggregate_dummy_spotify_token"))` call with the new `SpotifyClient::for_prompt_assembly()` constructor. Remove the now-dead temp-dir path comment.
- [x] 3.4 Add a boot-log assertion to an existing orchestrator integration test (or add a small new one) that confirms a clean boot with `/var/lib/radiobox/spotify-token.json` present (and refreshable) produces zero `SpotifyClient degraded` WARN lines. Confirm green.

## 4. Deploy verification (satellite)

- [x] 4.1 Deploy the change to UTM first: `make deploy-utm`. Confirm `journalctl -u radiobox-orchestrator.service` on the UTM shows zero `SpotifyClient degraded` WARN lines at boot (with a valid token in place).
- [x] 4.2 On the kitchen Pi, smoke-test `make spotify-auth CLIENT_ID=<id> PI_HOST=mazhewitt@radiobox-pi` end-to-end on a fresh PKCE pass. Confirm the token lands at `/var/lib/radiobox/spotify/spotify-token.json` with `root:root 600` ownership and no manual `sudo install` step.
- [x] 4.3 Smoke-test always-transfer on the Pi: open Spotify on the user's phone (leave it as the most recently focused Connect device but paused), then voice "hey jarvis, play the killers on spotify". Confirm playback comes out of the kitchen A10 MkII W via librespot — not the phone. Capture orchestrator log showing `PUT /v1/me/player` preceding `PUT /v1/me/player/play`.
- [x] 4.4 Reboot the Pi orchestrator; confirm the boot log shows no `SpotifyClient degraded` WARN when the token is valid.

## 5. Wrap-up

- [x] 5.1 Run `make test-all` (local + UTM); confirm green. (Local stage: all green. UTM stage: 43/44 probes pass; one transient ZW4 `/listening/start` envelope-shape flake unrelated to this change — tracked in `.scratch/verify-zw4-listening-start-flake/`. Probe passes in isolation.)
- [x] 5.2 Update `.scratch/spotify-pi-oauth-revoked/README.md` and `.scratch/spotify-select-radiobox-device-on-play-start/README.md` to point at this change (`Status: resolved-in spotify-reliability-followups` lines).
- [x] 5.3 Run `openspec verify --change spotify-reliability-followups`; address any artifact-coherence issues; then archive via `/opsx:archive`. (`openspec validate spotify-reliability-followups` → "valid". Ready for `/opsx:archive`.)
