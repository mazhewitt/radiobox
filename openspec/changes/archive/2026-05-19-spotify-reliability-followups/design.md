## Context

Three small Spotify reliability issues, all touching the same code surface (`crates/radiobox-orchestrator/src/spotify/mod.rs`, `crates/radiobox-orchestrator/src/skills/mod.rs`, `crates/radiobox-orchestrator/src/bin/spotify_auth.rs`). Bundling avoids three separate touches of the same files and the same operational re-test path. Source issues: `.scratch/spotify-pi-oauth-revoked/` (items 1 and 2 below) and `.scratch/spotify-select-radiobox-device-on-play-start/` (item 3).

Current state (verified 2026-05-18):

- `SpotifyClient::play_context` ([crates/radiobox-orchestrator/src/spotify/mod.rs:743-809](../../../crates/radiobox-orchestrator/src/spotify/mod.rs#L743-L809)) skips the transfer call when `device.is_active == true`. Documented as an optimisation; correct in isolation but trusts Spotify's `is_active` flag to mean "the kitchen Pi is the playback target", which Connect drift can violate.
- The aggregator-init dummy probe at [crates/radiobox-orchestrator/src/skills/mod.rs:73-76](../../../crates/radiobox-orchestrator/src/skills/mod.rs#L73-L76) constructs a `SpotifyClient` from a path under `std::env::temp_dir()` purely so the dummy can supply `system_prompt_fragment` + `tool_subset` for the aggregator. Real dispatch goes through `dispatch_play_spotify` against the real client. The dummy fires `SpotifyClient degraded` WARN on every boot regardless of the real token's health.
- `spotify-auth --pi-host` ([crates/radiobox-orchestrator/src/bin/spotify_auth.rs:351-363](../../../crates/radiobox-orchestrator/src/bin/spotify_auth.rs#L351-L363)) runs `scp <local> <target>:/var/lib/radiobox/spotify/spotify-token.json`. The target dir is `root:root 700`, so this scp fails with Permission denied for non-root SSH users. The operator workaround today: `scp <local> <target>:/tmp/spotify-token.json` then `ssh <target> sudo install -o root -g root -m 600 /tmp/spotify-token.json /var/lib/radiobox/spotify/spotify-token.json`.

## Goals / Non-Goals

**Goals:**

- Eliminate the "playback lands on the wrong device" failure mode for the Spotify play path in a multi-device household.
- Make `make spotify-auth` PI_HOST=... a single command for the operator — no manual `sudo install` step.
- Stop emitting `SpotifyClient degraded` WARN at boot when a real token is actually present.
- Keep changes mechanical and reviewable: targeted code edits, tight test updates, no architecture shift.

**Non-Goals:**

- Pre-warming transfer at wake-word time (covered in `.scratch/spotify-cold-first-play-latency` follow-up).
- Listening to Spotify Connect websocket / SDK callbacks for focus-stealing (over-engineered for this slice).
- Changing the on-disk token path layout (`/var/lib/radiobox/spotify/spotify-token.json`).
- Adding a non-interactive offline-refresh / token-health check to `make verify-pi` (separate ask in the source issue, not bundled here).

## Decisions

**1. Always-transfer on Spotify play — drop the `is_active` skip.**

`SpotifyClient::play_context` will unconditionally issue `PUT /v1/me/player` with `{ device_ids: [<resolved>], play: false }` before `PUT /v1/me/player/play`. The `play: false` flag keeps the documented restart side-effect off; Spotify's docs are silent on whether a "transfer to already-active device" is a no-op or a re-arm, but in either case the orchestrator's intent (route this play to the kitchen Pi) is satisfied.

Alternatives considered:

- **Transfer + poll until `device.is_active && device.id == ours`**: removes the (already-suppressed) restart side-effect but adds latency (≥ one extra round-trip plus poll budget). Bigger change than warranted by the observed pain.
- **Pre-warm transfer at wakeword fire**: more "innocent" transfers per wake event (any wake, not just Spotify-bound), keeps the play call single-round-trip but couples the satellite to Spotify state. Better as a follow-up if the +1 round-trip turns out to bite the canned-ack budget.
- **Keep `is_active` skip; trust Spotify**: rejected — the source issue is exactly that the trust is misplaced in a multi-device household.

Cost: one extra Web API round-trip per play (typically ≤100 ms warm). The canned-ack short-circuit window is the primary latency budget and is unchanged — the canned ack fires before the play call is issued.

**2. `make spotify-auth --pi-host` lands the token in place without manual escalation.**

Modify `scp_to_pi` in `crates/radiobox-orchestrator/src/bin/spotify_auth.rs` to:

1. `scp <local> <target>:/tmp/radiobox-spotify-token.<pid>.json` (user-writable path).
2. `ssh <target> sudo install -o root -g root -m 600 /tmp/radiobox-spotify-token.<pid>.json /var/lib/radiobox/spotify/spotify-token.json && rm -f /tmp/radiobox-spotify-token.<pid>.json`.

Alternatives considered:

- **Loosen target dir to group-writable**: rejected — relaxes the on-disk security posture documented in the `spotify-playback` spec (file mode `0600`, orchestrator-UID-owned). The whole point of the protected directory is that only root and the orchestrator UID can read the refresh token.
- **Have Ansible pre-place the file via `become: true`**: too much machinery for a one-shot interactive re-auth. The current shape (interactive PKCE → file transfer) is right; only the transfer is broken.
- **Document the manual `scp + ssh sudo install` recipe and call it done**: rejected — the user already burned an evening on this on 2026-05-17; documentation won't catch the next operator (likely the same user, six months later).

Trade-off: requires the SSH user on the Pi to have passwordless sudo for the `install` command. That's already true on the kitchen Pi (`mazhewitt` has NOPASSWD sudo via the deploy setup); on a fresh Pi without that, `make spotify-auth` will prompt for the sudo password interactively, which is acceptable behaviour for the operational shape.

**3. Suppress the dummy-probe WARN when the real token is present.**

The aggregator-init dummy `SpotifyClient` (built in `build_llm_aggregate`) exists only so `LlmAggregate::from_skills` can call `system_prompt_fragment()` / `tool_subset()` on the `SpotifySkill`. The dummy is never dispatched against. Two viable shapes:

- **A. Construct the dummy with a sentinel value that suppresses the boot-refresh attempt entirely** (e.g. a new `SpotifyClient::for_prompt_assembly()` constructor that skips the refresh probe). Cleanest, makes the intent legible at the call site.
- **B. Drop the boot-time refresh WARN to DEBUG** when the token path is the temp-dir sentinel `__radiobox_aggregate_dummy_spotify_token`. Smaller change, but conflates code-path with a magic-string check.

Picking **A**. The dummy's purpose is prompt assembly, not API readiness — give it a constructor that says so. The real `SpotifyClient` boot path (loaded from `/var/lib/radiobox/spotify/spotify-token.json`) keeps its existing degraded-state behaviour: a 4xx on the boot refresh still produces `WARN SpotifyClient degraded` so a genuinely revoked token is still loud.

## Risks / Trade-offs

- **[Risk]** Always-transfer adds one Web API round-trip per Spotify play, potentially eating into the latency budget on cold start. → **Mitigation**: the canned-ack short-circuit already fires before the play call; perceived latency is unchanged. If transfer-then-play measurably regresses observed play start on the warm path, fall back to transfer-then-poll with a tight budget (≤500 ms).
- **[Risk]** `transfer(device_id=ours, play: false)` against an *already-active* Radiobox device might restart current playback (Spotify's docs are ambiguous). → **Mitigation**: explicit `play: false`; check the existing wiremock test suite covers the "currently playing on Radiobox + new play call" sequence; if not, add a wiremock scenario before landing.
- **[Risk]** The `sudo install` half of the new `scp_to_pi` requires `NOPASSWD` sudo on the Pi for the operator account. On a fresh Pi or a misconfigured one, the command will prompt interactively (acceptable) or fail (surfaced clearly). → **Mitigation**: print the operator-visible diagnostic when `ssh sudo install` exits non-zero (existing `bail!("scp exited non-zero")` shape; mirror for the install step).
- **[Risk]** The "dummy probe suppression" change touches a path that's currently a useful canary for prompt-assembly construction bugs. → **Mitigation**: keep the dummy construction itself; only suppress its degraded-state log. If the dummy fails to construct, that's a separate panic surface and still loud.
- **[Trade-off]** Three changes in one bundle widens the implementation surface. Mitigated by writing each as an independent commit on the change branch, so any one can be reverted in isolation if the post-deploy test fails.
