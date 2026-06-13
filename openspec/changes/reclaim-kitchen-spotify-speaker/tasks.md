> **Session status (code + deploy plumbing landed; hardware/secret steps are user handoffs).**
> Groups 4, 5, 6 (orchestrator code) and the deploy plumbing in 2.2/2.3/3.1/3.2 are
> implemented and unit-tested locally (`cargo test -p radiobox-orchestrator`, with
> `PROTOC` pointed at a local protoc). The items marked **[BLOCKED:…]** below need the
> Pi/UTM hardware or the real kitchen credential secret and cannot be done from the
> dev host — see the handoff summary at the end of the apply session.

## 1. Pre-work: verify assumptions (satellite / Pi)

- [~] 1.1 Orchestrator token re-minted 2026-06-13 (account app `7da5b0`) and delivered to the Pi; orchestrator boots healthy, no `Degraded`. librespot/`Radiobox` is kitchen-owned (`1x4hfm5…`) and the blob matches — so the token and the device are the same kitchen account. Definitive `/v1/me/player/devices` enumeration is exercised by the first real play (the 8.1 voice test).
- [ ] 1.2 **[BLOCKED: needs Pi, live kitchen-owned device]** Capture the current kitchen `credentials.json` from the librespot cache while the kitchen account owns the device; record account id `1x4hfm5knxrmd2mgd9u3ibtlk`.
- [x] 1.3 Measured on the Pi (2026-06-13): sentinel-drop → librespot `Authenticated as 1x4hfm5…` ≈ **11s** (dominated by the `systemctl restart` stop/start cycle; auth itself is sub-second once restarted). Web API device-list entry lands a beat later → default raised to `RADIOBOX_RECLAIM_TIMEOUT_MS=20000`.
- [ ] 1.4 **[BLOCKED: needs UTM]** UTM probe for D2a: mount `credentials.json` read-only and confirm librespot 0.8 tolerates a zeroconf login it cannot persist (warning, not fatal). Record the result to choose D2a vs D2b. (Shipped D2b baseline per design; D2a stays an optional simplification.)

## 2. Deploy plumbing: kitchen credential secret (satellite)

- [ ] 2.1 **[BLOCKED: needs the captured blob (1.2) + the sops/age key]** Add the kitchen librespot credential blob to `deploy/ansible/inventory/group_vars/pi.sops.yml` (encrypted) as `librespot_kitchen_credentials` (raw `credentials.json` contents). The provisioning task is wired and skips cleanly until this var is present.
- [x] 2.2 Render it via `env_rendering` to a root-owned `0600` path `/var/lib/radiobox/spotify/librespot-kitchen-credentials.json` (mirrors the Hue-app-key sops task; `no_log`; gated on `librespot_enabled` + var defined).
- [x] 2.3 Shared sentinel directory: host bind-mount `/var/lib/radiobox/reclaim` into the orchestrator Quadlet (`:Z`, rw) — a stable host path the `.path` unit can watch (cleaner than a named `.volume`, whose host mountpoint is storage-driver-dependent). Dir created by `env_rendering`.

## 3. Deploy plumbing: host reclaim trigger (satellite)

- [x] 3.1 `radiobox-librespot-reclaim.service` oneshot (`env_rendering/files/radiobox-librespot-reclaim.sh`): cooldown-guard → restore kitchen blob into the `radiobox-librespot-cache` volume (resolve mountpoint via `podman volume inspect`, `install -m 600`) → `systemctl restart radiobox-librespot` → consume sentinel (`trap … EXIT`). `RemainAfterExit=no`.
- [x] 3.2 `radiobox-librespot-reclaim.path` watches `PathExists=/var/lib/radiobox/reclaim/reclaim.request`; both units installed to `/etc/systemd/system` + enabled by `quadlet_install` (gated on `librespot_enabled`, with removal-when-disabled).
- [ ] 3.3 **[DEFERRED: conditional on 1.4]** D2a read-only-mount variant. Shipped D2b baseline per design; only adopt D2a if the UTM probe shows librespot 0.8 tolerates a read-only cache.
- [x] 3.4 Validated **directly on the Pi** (2026-06-13) via a simulated takeover (rewrote the cache `credentials.json` username to a foreign value): dropping the sentinel → host oneshot restored the kitchen blob into `radiobox-librespot-cache`, restarted librespot, which re-authed as `1x4hfm5…`; sentinel consumed; cooldown marker written. A second drop within the window logged "within cooldown (12s < 30s) — skipping restart" and did not restart. (`.path` re-fire after the cooldown elapses still to confirm across a >30s gap, but each independent drop in testing fired correctly.)

## 4. Orchestrator: reclaim trigger client (mac-studio / orchestrator)

- [x] 4.1 `crates/radiobox-orchestrator/src/reclaim.rs` — `ReclaimClient` signals the host trigger (`signal()` writes sentinel) and `reclaim_for(probe)` polls until the device returns or the timeout (`config.reclaim_timeout_ms`, default 12s).
- [x] 4.2 Unit tests: device reappears within window → Some; never reappears → None (timeout); disabled → no-op; plus a wiremock composition test (`spotify/http_client.rs`) driving `reclaim_for` over the real `lookup_device_by_name`.
- [x] 4.3 Orchestrator-side cooldown (`reclaim_cooldown_ms`, default 30s) in `signal()` so auto-reclaim can't re-write the sentinel in a tight loop.

## 5. Orchestrator: auto-reclaim on failed play (mac-studio / orchestrator)

- [x] 5.1 `skills/spotify.rs` `resolve_and_play` routes the user-initiated device-lookup `Ok(None)` through `reclaim_kitchen_device` + single retry before speaking `SPOTIFY_SPEAKER_OFFLINE`. (A `play_context` 404 is a deliberate non-reclaim site — documented inline; reclaiming post-lookup risks a loop. critic B1/B2.)
- [x] 5.2 Background ducking `pause`/`unpause` (`http/listening.rs`, `playback_ops/resume.rs`, `playback_control`) call the client directly and never reach `resolve_and_play`/reclaim — structurally guaranteed (verified by call-site audit).
- [x] 5.3 Tests: reclaim-restores → device returned for retry; reclaim-fails → None → offline error (wiremock composition tests); voice-command dispatch failure path (`tests/reclaim_voice_command.rs`).

## 6. Orchestrator: reclaim voice command (mac-studio / orchestrator)

- [x] 6.1 `skills/reclaim_speaker.rs` — `ReclaimSpeakerSkill`, claim regex `(?i)\b(take back|reclaim|reset|get back|take over)\b.*\bkitchen speaker\b` (verb + object; can't steal zone/lights/volume/now-playing/spotify claims). Registered after `SpotifySkill`.
- [x] 6.2 Dispatch → `reclaim_kitchen_device` → confirmation "OK — the kitchen speaker is back." on success, shared offline error on failure.
- [x] 6.3 Tests: 9 positive/negative claim tests (incl. non-collision with lights/volume/zone/now-playing/play), pure `reclaim_response`, manifest, plus the integration dispatch test in 5.3. Snapshot pins updated.

## 7. Specs + validation

- [x] 7.1 `openspec validate reclaim-kitchen-spotify-speaker --strict` passes.
- [~] 7.2 `cargo test -p radiobox-orchestrator` green locally (937 lib + integration, `PROTOC` set). **[BLOCKED: needs the test runner host/UTM]** for the full `make test-local` / `make test-all` harness.
- [~] 7.3 Deployed to the **Pi** via `update.yml` (2026-06-13, `failed=0`): the new host units + sentinel bind mount installed and the reclaim-enabled orchestrator image (`d434a8a`) shipped + healthy. (Note: the units are plain systemd units installed by role tasks, which `update.yml` re-runs — so the update path covers them. A `make test-from-scratch-deployment` / bootstrap pass on UTM is still worth running to confirm the bootstrap path also installs them.)

## 8. Pi validation

- [~] 8.1 Components all validated on the Pi: host reclaim mechanism (3.4), device re-registration after reclaim (8.2), the retried-play 403 "Restriction violated" handling (see note below), and the `DeviceNotFound`→reclaim wiring (unit tests). The only un-exercised piece is the live foreign-cast trigger itself — confirm opportunistically next real takeover (or with a second phone on a non-kitchen account).
- [x] 8.2 **PASSED on the Pi** (2026-06-13, user-confirmed). Voice "take back the kitchen speaker" → orchestrator logged `reclaim: signalled host reclaim trigger` → `reclaim: Radiobox re-registered after reclaim` → routed `skill="reclaim-speaker"` and spoke the ack. Full orchestrator→host→librespot→Web-API-verify loop confirmed.
- [~] 8.3 Offline-error fallback path is unit-tested (`reclaim_for` timeout → None → spoken offline error; `tests/reclaim_voice_command.rs`); live stale-blob scenario not forced on hardware.

> **Bug found + fixed during 8.x (commit `1377800`):** a `play_spotify` issued right
> after a reclaim restarted librespot returned Spotify HTTP 403 "Restriction violated"
> while playback still started, but the orchestrator spoke "Spotify isn't reachable".
> `play_context` now treats 403 "Restriction violated" as benign (music is the ack);
> non-restriction 403s still surface. This also hardens the auto-reclaim retry path (8.1).
> User-confirmed working on the Pi.
