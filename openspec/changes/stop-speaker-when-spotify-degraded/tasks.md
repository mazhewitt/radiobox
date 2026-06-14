# Tasks: stop-speaker-when-spotify-degraded

> Drafted 2026-06-14 from `.scratch/spotify-refresh-token-revoked/` bug #2. Scope is
> the degraded-stop fallback only; root-cause revocation (bug #1) is a separate
> needs-info investigation. Items needing the Pi or a from-scratch deploy are marked
> **[BLOCKED:…]** — they cannot be done from the dev laptop.

## 1. Pre-work: confirm assumptions

- [ ] 1.1 Confirm a bare `systemctl restart radiobox-librespot` stops autonomous playback and the `Radiobox` device re-registers (matches the 2026-06-13 manual workaround). Measure restart→stopped latency on the Pi to size the spoken confirmation timing.
- [ ] 1.2 Confirm the user-initiated stop/pause path is structurally separable from background ducking pause (so D4's scoping holds) — call-site audit of `playback_control` vs the ducking `pause` callers (`http/listening.rs`, `playback_ops/resume.rs`).
- [ ] 1.3 Decide the open questions in design.md: (a) `current_provider == Spotify` scope vs `stop_everything` unconditional; (b) shared vs sibling sentinel directory; (c) confirmation wording + activations `outcome` tag.

## 2. Deploy plumbing: host force-stop trigger (satellite)

- [ ] 2.1 `radiobox-librespot-forcestop.service` oneshot (`env_rendering/files/radiobox-librespot-forcestop.sh`): cooldown-guard → `systemctl restart radiobox-librespot` → consume sentinel (`trap … EXIT`). `RemainAfterExit=no`. Restart-only — NO credential restore (D1/D3).
- [ ] 2.2 `radiobox-librespot-forcestop.path` watches `PathExists=<sentinel>`; both units installed + enabled by `quadlet_install`, gated on `librespot_enabled`, with removal-when-disabled (mirror the reclaim units).
- [ ] 2.3 Sentinel directory: reuse `/var/lib/radiobox/reclaim` with filename `forcestop.request`, or a sibling `/var/lib/radiobox/forcestop` bind-mounted into the orchestrator Quadlet (`:Z`, rw) — per 1.3(b). Dir created by `env_rendering`.
- [ ] 2.4 **[BLOCKED: needs Pi]** Validate on the Pi via a simulated degraded state: drop the sentinel → oneshot restarts librespot → playback stops, device re-registers; second drop within cooldown is skipped.

## 3. Orchestrator: force-stop trigger client

- [ ] 3.1 Add a force-stop trigger client (new module or a generalisation of `reclaim::ReclaimClient`): cooldown-guarded `signal()` that writes the force-stop sentinel. Reuse the reclaim cooldown shape (`DEFAULT_RECLAIM_COOLDOWN`).
- [ ] 3.2 Config wiring (sentinel path, cooldown ms, `enabled` kill-switch) from `Config` at boot, mirroring `ReclaimConfig`.
- [ ] 3.3 Unit tests: signal writes sentinel; cooldown suppresses a second signal; disabled → no-op.

## 4. Orchestrator: degraded-stop fallback

- [ ] 4.1 In the `playback_control` Spotify stop/pause branch (`skills/spotify.rs` / the provider-routing impl), detect `SpotifyError::Degraded` from the `PUT /v1/me/player/pause` call and, for a **user-initiated** intent, call the force-stop trigger and return a spoken confirmation instead of the bare error.
- [ ] 4.2 Ensure background ducking `pause`/`unpause` callers do NOT reach this fallback (D4) — verified by call-site audit (1.2).
- [ ] 4.3 Add the spoken-confirmation constant and the activations `outcome` tag (per 1.3(c)).
- [ ] 4.4 Tests: degraded user stop → force-stop signalled + confirmation spoken; degraded play → existing authorisation error, no signal; degraded background pause → no signal.

## 5. Verification

- [ ] 5.1 `cargo test -p radiobox-orchestrator` green.
- [ ] 5.2 **[BLOCKED: structural deploy]** `make test-from-scratch-deployment` (new units) then `make test-all`.
- [ ] 5.3 **[BLOCKED: needs Pi + a real/simulated degraded token]** Live: induce `Degraded`, start Spotify playback, say "stop" → speaker halts, confirmation spoken; say "play X on spotify" → still speaks the authorisation error.

## 6. Docs

- [ ] 6.1 Update `.scratch/spotify-refresh-token-revoked/` to mark bug #2 promoted to this change; keep bug #1 as the open needs-info root-cause item.
- [ ] 6.2 On archive: sync the `spotify-degraded-stop` capability into `openspec/specs/` and cross-link it from `spotify-speaker-reclaim` (sibling host triggers).
