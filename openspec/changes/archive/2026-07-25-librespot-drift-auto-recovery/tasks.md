# Tasks: librespot-drift-auto-recovery

## 1. Restart-completion stamp (host + orchestrator plumbing)

- [x] 1.1 [satellite] Add the completion-stamp write to the reclaim oneshot script template (after `systemctl restart radiobox-librespot` returns) — edit the `.j2` source under the Ansible role, not `deploy/satellite/quadlets`
- [x] 1.2 [satellite] Add the same stamp write to the force-stop oneshot script template
- [x] 1.3 Extend `ReclaimClient` (`crates/radiobox-orchestrator/src/reclaim.rs`): record signal time; probe accepts re-registered only when stamp mtime > signal time AND device listed (TDD — unit test with a fake stamp file: presence-without-stamp keeps polling, stamp+presence succeeds)
- [x] 1.4 Regression test for the 07-11 race: probe sequence "device listed, no post-signal stamp" (zombie re-registration) must NOT satisfy the poll

## 2. Reclaim retry-on-transfer-500 (orchestrator)

- [x] 2.1 In `skills/spotify.rs`, make a 5xx transfer failure on the post-reclaim retried play non-terminal: resume stamp+device polling for the remaining window and retry the play exactly once more (TDD — wiremock sequence: devices-missing → reclaim → listed+stamp → transfer 500 → transfer 204; assert two retries max and no spoken error)
- [x] 2.2 Timeout path test: stamp never appears → offline error spoken, no transfer/play issued after expiry

## 3. Reactive drift recovery on listed-but-500 (orchestrator)

- [x] 3.1 In `skills/spotify.rs`, route a user-initiated play whose transfer 5xxs against a LISTED device to the restart-only trigger (`spotify-degraded-stop` force-stop client), then reuse the stamp+device wait and single retry from group 2 (TDD — wiremock: listed → 500 → stamp+listed → 204)
- [x] 3.2 Confirm background ducking `pause`/`unpause` still log-and-continue (existing carve-out test extended to the new path — pinned as `ducking_pause_5xx_is_unreachable_not_transfer_failed`: pause 5xx stays `Unreachable`, so it can never enter the `TransferFailed` recovery arm)

## 4. Proactive drift watcher (host, prod Pi only)

- [x] 4.1 [satellite] Write `librespot-driftwatch.sh`: follow `journalctl -u radiobox-librespot -f`, match ≥N re-`Authenticated` within W seconds co-occurring with dealer channel-closed lines, cooldown-guarded `systemctl restart radiobox-librespot`; N/W/cooldown from an env file
- [x] 4.2 Unit-test the matcher against replayed journal fixtures: the 2026-07-11 Loki capture (must fire) and a healthy track-load session (must not fire) — extract fixtures from Loki first (plus a sparse-reconnect-churn must-not-fire fixture; fixtures under `deploy/_lib/tests/fixtures/librespot/`)
- [x] 4.3 [satellite] Ansible: install script + `radiobox-librespot-driftwatch.service` (host unit, prod-gated like the other librespot trigger units), tune thresholds from the Loki capture (N=3, W=90s, cooldown 600s — fires at 15:47:31 on the capture, 13s into the loop)
- [x] 4.4 [satellite] Extend the verification role: driftwatch unit active on prod; stamp path present/writable

## 5. Deploy and verify

- [x] 5.1 `make test-all` green (VM covers orchestrator/wiremock paths; watcher tests run locally)
- [x] 5.2 [satellite] `make update-pi` + `make verify-pi`; confirm driftwatch running and reclaim/force-stop oneshots write stamps (trigger force-stop manually once) — deployed 2026-07-12; verify-pi green; driftwatch live (threshold=3 window=90s cooldown=600s, Loki 10:09/10:16); manual force-stop at 10:38 restarted librespot in ~11s and wrote the completion stamp
- [x] 5.3 Watch Loki for the next natural drift: confirm watcher restart fires before any failed user turn, or reactive path recovers within the turn; record the outcome in the scratch issue and close it — MOVED 2026-07-25 to `.scratch/librespot-connect-session-drift/README.md` (Status: ready-for-human): the mechanism is shipped and prod-verified; the passive observation continues in the scratch tracker so this change can archive.
