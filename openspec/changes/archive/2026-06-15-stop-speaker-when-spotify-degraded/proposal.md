## Why

When the orchestrator's Spotify Web API refresh token is revoked, `SpotifyClient` enters its `Degraded` state and every Web API call fails before leaving the box (`spotify/token.rs` → `SpotifyError::Degraded`). librespot, the Connect receiver, keeps playing autonomously because playback does not need the orchestrator once a context is loaded. The result, observed live on the Pi on 2026-06-13: a voice-started album kept auto-advancing and **voice "stop" could not halt it** — the orchestrator's `PUT /v1/me/player/pause` returned `Degraded`, the speaker played on, and the only recovery was an SSH `systemctl restart radiobox-librespot`. A user has no way to silence their own kitchen speaker by voice exactly when something has already gone wrong.

This change addresses the **robustness** half of `.scratch/spotify-refresh-token-revoked/` (bug #2). It does NOT attempt to fix the root cause of the revocation itself (bug #1 — a separate `needs-info` investigation into stray token consumers / shared client_ids); a degraded token still means no play/resume until it is re-minted. The goal here is narrow and important: **"stop" must always be able to halt the speaker, even when Spotify control is dead.**

## What Changes

- When a **user-initiated** stop/pause is dispatched while `current_provider == Spotify` and the Spotify Web API call returns `Degraded`, the orchestrator SHALL fall back to halting the speaker by restarting the `radiobox-librespot` unit (which drops the Connect session and stops autonomous playback — the documented manual workaround, now automated). It SHALL speak a confirmation.
- Add a **privilege-separated host force-stop trigger** so the containerized orchestrator can drive a `systemctl restart radiobox-librespot` it cannot perform from inside its own container — reusing the proven sentinel + `.path`-watched oneshot pattern from `spotify-speaker-reclaim`, but with a **restart-only** oneshot (no credential restore).
- The fallback is scoped to stop/pause intents. A degraded `play`/`resume`/`next` utterance keeps today's behaviour (speaks "Spotify isn't authorised") — you can always silence the speaker, but you cannot start new playback on a dead token.
- Background audio-ducking `pause`/`unpause` calls (listening-start, etc.) SHALL NOT trigger the force-stop — they stay best-effort, as with reclaim.
- Deploy: install the new host trigger unit(s). **BREAKING (deploy):** adds a new systemd `.path` + oneshot → requires a from-scratch deployment, not a value-only redeploy.

## Capabilities

### New Capabilities
- `spotify-degraded-stop`: the ability to halt the kitchen speaker by voice when the Spotify Web API client is `Degraded`, via a privilege-separated host force-stop trigger that restarts `radiobox-librespot`; the cooldown/safety guards; and the scoping to user-initiated stop/pause intents only.

### Modified Capabilities
- None. The behaviour is additive: the existing `playback` requirement "playback_control routes by current_provider" specifies that a Spotify stop calls `PUT /v1/me/player/pause` but leaves the `Degraded` *outcome* of that call unspecified; this change specifies it. The existing `spotify-playback` "Degraded state produces a spoken error" scenario is play-scoped ("play the Beatles on Spotify") and is unchanged.

## Impact

- **Rust orchestrator** (`radiobox-orchestrator`): a force-stop trigger client (mirrors `reclaim::ReclaimClient` — sentinel write + cooldown); the `playback_control` stop/pause Spotify branch wired to detect `SpotifyError::Degraded` and signal the force-stop instead of returning the bare error; a spoken confirmation constant.
- **Deploy/Ansible**: a new host `radiobox-librespot-forcestop.path` + `radiobox-librespot-forcestop.service` oneshot (restart-only); reuse of the existing `/var/lib/radiobox/reclaim` shared sentinel directory (or a sibling `/var/lib/radiobox/forcestop`); `quadlet_install` / `env_rendering` templates; gated on `librespot_enabled`.
- **Testing**: structural bootstrap change (new units) → `make test-from-scratch-deployment` required; plus orchestrator unit tests for the degraded-stop branch and Pi live verification of the trigger.
- **Out of scope**: the root-cause revocation investigation (bug #1); any change to the Spotify token/PKCE auth flow; force-stopping when `current_provider != Spotify` (see design open question); reclaim's `DeviceNotFound` path (distinct trigger, unchanged).
