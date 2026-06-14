## Context

The orchestrator (`crates/radiobox-orchestrator`, Rust/axum, unprivileged container, `Network=host`) controls Spotify through the Web API as the kitchen account. Its `SpotifyClient` enters a `Degraded` state (`spotify/types.rs:17`, raised from `spotify/token.rs:75,109,136,161`) when the refresh token is rejected (`invalid_grant` / "Refresh token revoked"). In that state every Web API call — including `PUT /v1/me/player/pause` for a voice "stop" — fails before reaching Spotify.

librespot (the `radiobox-librespot` Quadlet container, root systemd unit) holds the loaded playback context and **keeps playing without the orchestrator**. So when the token dies mid-session, the speaker is "stuck on" with no voice recourse (field-observed on the Pi, 2026-06-13). The documented manual fix is `sudo systemctl restart radiobox-librespot`, which drops the Connect session and stops playback while leaving the device registered and re-usable.

The `spotify-speaker-reclaim` change (archived 2026-06-13) already built a **privilege-separated host trigger** for exactly the "orchestrator-in-a-container needs to act on the host librespot unit" problem: `reclaim::ReclaimClient` (`crates/radiobox-orchestrator/src/reclaim.rs`) drops a cooldown-guarded sentinel into a host-bind-mounted directory (`/var/lib/radiobox/reclaim`); a host `radiobox-librespot-reclaim.path` unit watches it and runs a oneshot (`env_rendering/files/radiobox-librespot-reclaim.sh`) that restores the kitchen credential blob and `systemctl restart radiobox-librespot`.

This change reuses that *pattern* for a different purpose.

## Goals / Non-Goals

**Goals:**
- A user-initiated voice "stop" (or "pause") SHALL halt the kitchen speaker even when the Spotify Web API client is `Degraded`.
- Reuse the proven privilege-separated host-trigger mechanism rather than inventing a new long-running service.

**Non-Goals:**
- Fixing the root cause of token revocation (bug #1 — separate `needs-info`).
- Restoring Spotify *control* (play/resume) on a dead token — that needs a re-mint; only halting is in scope.
- Force-stopping when `current_provider != Spotify` (see Open Questions).
- Changing reclaim's `DeviceNotFound` path.

## Decisions

### D1 — Force-stop = restart librespot, no credential restore
The manual workaround proves a bare `systemctl restart radiobox-librespot` is sufficient to stop autonomous playback (it drops the Connect session; the device re-registers and stays usable). Unlike reclaim — which must restore the kitchen credential blob because a *takeover* corrupted the live cache — a degraded *token* does not corrupt librespot's cache, so no restore is needed or wanted. The force-stop oneshot therefore does **restart only**, giving it a single clear responsibility and avoiding coupling to the (possibly stale) reclaim blob.

### D2 — A distinct trigger, not reuse of the reclaim unit
Reclaim fires on `DeviceNotFound` and restores credentials; force-stop fires on `Degraded` and only restarts. They are semantically distinct and must not be conflated (firing reclaim's restore on a degraded token would silently swap in stale credentials). So this adds a **new** `radiobox-librespot-forcestop.path` + `radiobox-librespot-forcestop.service` oneshot. They MAY share the sentinel directory and the cooldown-guard convention; the sentinel filename differs (`forcestop.request` vs `reclaim.request`).

### D3 — Fallback fires on the `Degraded` outcome of a user stop, not pre-emptively
The orchestrator still issues the normal `PUT /v1/me/player/pause` first (per the existing `playback_control routes by current_provider` requirement). Only when that call returns `SpotifyError::Degraded` does the force-stop fallback fire. This keeps the happy path unchanged and means the fallback is reached exactly in the broken state it is designed for.

> **Apply-time refinement (2026-06-14).** Code audit of `skills/playback_control/pause_resume_stop.rs` found `dispatch_spotify_playback` short-circuits on a **pre-flight** `is_degraded()` check (`pause_resume_stop.rs:20`) *before* it ever calls `pause()` — so a degraded "stop" returns the bare authorisation error at the pre-flight, never reaching the post-call `Degraded` arm. The fallback therefore hooks the **pre-flight** check (for `Stop`/`Pause` it signals force-stop instead of returning the error). The post-call `Degraded` arm is also routed to the same fallback for defence in depth (covers the narrow race where the token dies *between* the pre-flight check and the `pause()` call). Net effect is unchanged from D3's intent — happy path untouched, fallback reached exactly in the degraded state — but the hook point is the pre-flight guard, not solely the call result.

### D4 — Scoped to user-initiated stop/pause; background ducking excluded
Mirrors reclaim's split: only a user-intent stop/pause triggers the host action. Background ducking `pause`/`unpause` (listening-start, etc.) stay best-effort log-and-continue, so a degraded token cannot make every wake-word fire restart librespot. Structurally, these go through the direct client calls, not the `playback_control` user path.

### D5 — Spoken confirmation even on the degraded path
On a successful force-stop signal the orchestrator speaks a confirmation (e.g. "Stopping the kitchen speaker.") so the user knows the command landed, distinct from the play-path "Spotify isn't authorised" error.

### D6 — Cooldown reuses reclaim's guard shape
A cooldown-guarded `signal()` (orchestrator-side) plus a host-oneshot cooldown backstop, identical in shape to `reclaim` (`DEFAULT_RECLAIM_COOLDOWN`), so a user mashing "stop" can't storm the restart.

## Open Questions

1. **Provider-unknown autonomous playback.** If librespot is auto-advancing but the orchestrator's `current_provider` is not `Spotify` (e.g. after an orchestrator restart that lost state), a "stop" would not route to the Spotify branch and the fallback would not fire. Scope this change to `current_provider == Spotify` (the observed incident shape) and treat "speaker playing, provider unknown" as a follow-up. Decide whether `stop_everything` should signal force-stop unconditionally when `librespot_enabled`.
2. **Shared vs sibling sentinel directory.** Reuse `/var/lib/radiobox/reclaim` with a distinct filename, or a sibling `/var/lib/radiobox/forcestop`? Sibling is cleaner isolation; shared avoids a second bind mount. Lean sibling.
3. **Confirmation wording / activations outcome tag.** Pick the spoken string and the `outcome` value recorded in the activations buffer (e.g. `outcome = degraded_force_stop`).

## Resolved at apply (2026-06-14, task 1.3)

- **(a) Scope.** `current_provider == Spotify` only. The hook point `dispatch_spotify_playback` is *inherently* reached only when the provider is Spotify (the BBC branch is a sibling function), so the scoping is structural, not a runtime `current_provider` check. `stop_everything` unconditional force-stop when `librespot_enabled` is deferred as the "provider-unknown autonomous playback" follow-up (open question 1).
- **(b) Sentinel directory.** **Reuse** `/var/lib/radiobox/reclaim` with filename `forcestop.request` (default `RADIOBOX_FORCESTOP_SENTINEL_PATH`). Rationale: that directory is *already* bind-mounted into the orchestrator container unconditionally (`radiobox-orchestrator.container.j2:36`), so a sibling dir would add a second structural bind mount for no benefit; the reclaim `.path` watches the specific file `reclaim.request`, so a `forcestop.request` sibling file in the same dir cannot cross-trigger reclaim. This overrides the design's earlier "lean sibling" since the shared mount already exists.
- **(c) Confirmation + outcome tag.** Spoken: **"Stopping the speaker."** Activations `result.outcome = "degraded_force_stop"`. The degraded force-stop returns a *success* `SkillOutcome` carrying `confirmation: Some(Confirmation::text(...))` (the router speaks it), distinct from a normal silent stop and from the play-path "isn't authorised" error.

### Config (task 3.2)
Dedicated fields mirror `ReclaimConfig`: `forcestop_enabled` (env `RADIOBOX_FORCESTOP_ENABLED`, default `true`), `forcestop_sentinel_path` (env `RADIOBOX_FORCESTOP_SENTINEL_PATH`, default `/var/lib/radiobox/reclaim/forcestop.request`), `forcestop_cooldown_ms` (env `RADIOBOX_FORCESTOP_COOLDOWN_MS`, default `30000`). The force-stop client has no poll/timeout (unlike reclaim, it does not wait for the device to re-register — it just stops).
