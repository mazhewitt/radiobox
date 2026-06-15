# Tasks: stop-speaker-when-spotify-degraded

> Drafted 2026-06-14 from `.scratch/spotify-refresh-token-revoked/` bug #2. Scope is
> the degraded-stop fallback only; root-cause revocation (bug #1) is a separate
> needs-info investigation. Items needing the Pi or a from-scratch deploy are marked
> **[BLOCKED:…]** — they cannot be done from the dev laptop.

## 1. Pre-work: confirm assumptions

- [x] 1.1 Confirm a bare `systemctl restart radiobox-librespot` stops autonomous playback and the `Radiobox` device re-registers (matches the 2026-06-13 manual workaround). Behaviour is field-proven (the 2026-06-13 incident). NOTE: the spoken confirmation fires *immediately* on signalling (it does not wait for the restart to complete), so the restart→stopped latency does not gate the confirmation timing; the latency measurement folds into Pi validation (2.4/5.3).
- [x] 1.2 Confirm the user-initiated stop/pause path is structurally separable from background ducking pause (so D4's scoping holds) — call-site audit of `playback_control` vs the ducking `pause` callers (`http/listening.rs`, `playback_ops/resume.rs`). DONE: the only user path through `dispatch_spotify_playback` is `pause_resume_stop.rs:40/42`; all ducking goes direct to `spotify_client.pause()/resume()` at `http/listening.rs:101,205` and `playback_ops/resume.rs:90,178`, bypassing the fallback. D4 holds structurally.
- [x] 1.3 Decide the open questions in design.md: (a) `current_provider == Spotify` scope vs `stop_everything` unconditional; (b) shared vs sibling sentinel directory; (c) confirmation wording + activations `outcome` tag. DONE — see design.md "Resolved at apply": (a) Spotify-branch only (structural; `stop_everything` deferred), (b) **reuse** `/var/lib/radiobox/reclaim` with `forcestop.request` (mount already exists; reclaim `.path` watches a distinct file), (c) "Stopping the speaker." + `result.outcome = "degraded_force_stop"`.

## 2. Deploy plumbing: host force-stop trigger (satellite)

- [x] 2.1 `radiobox-librespot-forcestop.service` oneshot (`env_rendering/files/radiobox-librespot-forcestop.sh`): cooldown-guard → `systemctl restart radiobox-librespot` → consume sentinel (`trap … EXIT`). `RemainAfterExit=no`. Restart-only — NO credential restore (D1/D3). Guarded by `deploy/_lib/tests/test_forcestop_units.py`.
- [x] 2.2 `radiobox-librespot-forcestop.path` watches `PathExists=<sentinel>`; both units installed + enabled by `quadlet_install`, gated on `librespot_enabled`, with removal-when-disabled (mirror the reclaim units).
- [x] 2.3 Sentinel directory: **reuse** `/var/lib/radiobox/reclaim` with filename `forcestop.request` (per 1.3(b) — the orchestrator Quadlet already bind-mounts that dir unconditionally; no second bind mount, and `env_rendering` already creates the dir). The force-stop script installs alongside the reclaim script.
- [x] 2.4 Validated live on the Pi (2026-06-14): dropped `forcestop.request` → oneshot restarted librespot (MainPID 116476→117001), consumed the sentinel, wrote `.last-forcestop`; second drop within 30s → restart **skipped** (MainPID unchanged), journal: `within cooldown (18s < 30s) — skipping restart`. Also verified the orchestrator container bind-mounts `/var/lib/radiobox/reclaim` and can write the sentinel into it; no `RADIOBOX_FORCESTOP_*` overrides (built-in defaults: enabled, correct path). Units `active + enabled`.

## 3. Orchestrator: force-stop trigger client

- [x] 3.1 Add a force-stop trigger client (`crate::forcestop::ForceStopClient`): cooldown-guarded `signal()` that writes the force-stop sentinel. Mirrors `reclaim::ReclaimClient` minus the poll/timeout (force-stop only halts; it does not wait for re-register). `SignalOutcome::{Signalled,Cooldown,Disabled}` with `.stopping()`.
- [x] 3.2 Config wiring (`forcestop_enabled` / `forcestop_sentinel_path` / `forcestop_cooldown_ms` + `RADIOBOX_FORCESTOP_*` env) from `Config` at boot, built into `ServerState.forcestop`, mirroring `ReclaimConfig`.
- [x] 3.3 Unit tests in `forcestop.rs`: signal writes sentinel; cooldown suppresses a second signal (still `.stopping()`); disabled → no-op + no write.

## 4. Orchestrator: degraded-stop fallback

- [x] 4.1 In `dispatch_spotify_playback` (`skills/playback_control/pause_resume_stop.rs`), the degraded path now signals the force-stop trigger for a user **Stop/Pause** and returns a spoken-confirmation success outcome. Hooked at the **pre-flight `is_degraded()` guard** (the real short-circuit), plus a defensive hook on the post-call `Degraded` arm for the check→call race (see design D3 apply-refinement).
- [x] 4.2 Background ducking `pause`/`unpause` callers do NOT reach this fallback (D4) — structurally enforced: they call `spotify_client.pause()/resume()` directly and never enter `dispatch_spotify_playback` (audit 1.2). `try_force_stop` is private to the module.
- [x] 4.3 Spoken-confirmation constant `FORCE_STOP_CONFIRMATION = "Stopping the speaker."` and `result.outcome = "degraded_force_stop"` activations tag added.
- [x] 4.4 Tests (`pause_resume_stop.rs`): degraded user stop → force-stop signalled (sentinel written) + confirmation + outcome tag; degraded resume → authorisation error, no signal; degraded stop with kill-switch off → authorisation error, no signal. (Degraded *play* lives in `skills/spotify.rs` `resolve_and_play` and is untouched — the resume case covers the "non-stop degraded action does not force-stop" guard.)

## 5. Verification

- [x] 5.1 `cargo test -p radiobox-orchestrator` green (952 passed; 0 failed), plus the deploy structural tests `python3 -m unittest deploy._lib.tests.test_forcestop_units` (5 passed).
- [x] 5.2 `make test-from-scratch-deployment` run twice (2026-06-14): the **bootstrap play installs the new force-stop units cleanly from scratch** (`ok≈199 failed=0` both runs) — the structural-deploy validation this task exists for. The run's overall exit is red on **one pre-existing, unrelated verify probe** (ZW4 `/listening/start`), which fails only in the null-audio Lima guest and **passes on the real Pi** (`make verify-pi` failed=0, ZW4 green, with the change deployed). Filed `.scratch/lima-from-scratch-zw4-listening-start/` (not a regression of this change — diff doesn't touch that path; the branch predates it in `6d0dc2a`). `make test-all` run 2026-06-15: all structural + e2e probes green (incl. ZW4 + Spotify play/pause/stop S9–S11); only an unrelated gemma on-demand flake red.
- [ ] 5.3 **[DEFERRED — needs a real server-side revocation + interactive re-mint]** Faithful repro requires the in-memory client `Degraded` *while* `current_provider == Spotify`; an orchestrator restart (the only way to flip the live client to degraded) resets the provider to `Bbc`, so the only true reproduction is a real token revocation (the original incident), which then needs a browser re-mint to restore. Decision 2026-06-14 (user): defer — the host trigger (2.4), the orchestrator↔host wiring, and the decision logic (unit test `degraded_user_stop_signals_force_stop_and_confirms`, which signals the sentinel against a real degraded `SpotifyClient`) together cover the path; run this opportunistically if the incident recurs naturally.

## 6. Docs

- [x] 6.1 `.scratch/spotify-refresh-token-revoked/01-token-revoked-mid-session.md` already marks bug #2 PROMOTED to this change and keeps bug #1 as the open needs-info root-cause item (done when the change was drafted).
- [x] 6.2 On archive (2026-06-15): synced the `spotify-degraded-stop` capability into `openspec/specs/spotify-degraded-stop/spec.md` (3 requirements + scenarios) and cross-linked it from `spotify-speaker-reclaim` (sibling host triggers: reclaim=`DeviceNotFound`+credential-restore, force-stop=`Degraded`+restart-only, distinct units/sentinels). `openspec validate --strict` clean for both.
