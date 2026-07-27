# Spotify degraded state is invisible to /health and verify-pi — revoked token was a silent 11-day outage

Status: FIXED 2026-07-12 — DEPLOYED to prod 2026-07-14 (confirmed via Loki deploy trace, see Comments); closeable — /health now carries an informational `spotify {configured, degraded, reason}` block (never flips overall status), and the verification role asserts `not spotify.degraded` on prod (`when: not spotify_mock_enabled`)
Priority: high
Reported: 2026-07-08
Reporter: mazda (prod — "sorry spotify isn't authorised" recurrence, diagnosed same day)

## Symptom

The Pi's Spotify refresh-token family was revoked 2026-06-27 ~23:14 CEST
(see `01-token-revoked-mid-session.md` + Comments). Nothing surfaced it:

- 88 failed refresh attempts over 11 days, each logged only as a `WARN spotify:`
  journal line and a spoken "Sorry, Spotify isn't authorised right now."
- `GET /health` stayed green the whole time.
- `make verify-pi` passed the whole time.

The only detection path was a human noticing the spoken error and asking for a
diagnosis. Mean-time-to-detect was bounded by kitchen usage, not by monitoring.

## Why

1. **`/health` doesn't include Spotify.** `get_health`
   (`crates/radiobox-orchestrator/src/http/status.rs`) probes exactly four
   dependencies — Ollama, resolver, TTS, WhatsApp — via `tokio::join!`. The
   `SpotifyClient` is not among them, even though its degraded state is already
   tracked in memory and queryable for free (`SpotifyClient::is_degraded()` in
   `spotify/token.rs` — a mutex read, no network I/O).
2. **verify only checks the *mock*.** `deploy/ansible/roles/verification/tasks/main.yml`
   asserts `radiobox-spotify-mock` is active *when `spotify_mock_enabled`* (dev VM).
   On prod (`spotify_mock_enabled: false`) there is no Spotify assertion at all —
   no token-validity check, no degraded check.

## Proposed fix

1. Add a `spotify` field to `HealthResponse`:
   `{ configured: bool, degraded: bool, reason: Option<String> }`, populated from
   `is_degraded()`. Zero-latency (in-memory), so it doesn't threaten the
   liveness-critical `/health` budget.
2. **Constraint:** `/health` is wired to Quadlet `HealthOnFailure=kill`. A revoked
   token is not a liveness failure — the field must be informational and MUST NOT
   flip the overall health status, or a revoked token becomes a restart storm.
   (Same pattern as the wakeword endpoint: dependency degradation stays HTTP 200,
   read the body.)
3. Add a prod-side verify assertion (`when: not spotify_mock_enabled`): fetch
   `/health`, fail when `spotify.degraded` is true. This makes every deploy and
   every `make verify-pi` a detection point.
4. Optional deeper check: assert the last event in
   `/var/lib/radiobox/spotify/token-events.jsonl` is not `revoked` — catches the
   case where the orchestrator restarted after revocation and hasn't attempted a
   refresh yet (degraded flag only set lazily on first use).

## Test surface

- Rust: unit test that `HealthResponse` serialises the degraded reason when the
  client is degraded, and that overall health stays OK (existing
  `refresh_4xx_flips_client_to_degraded` in `spotify/token.rs` shows how to build
  a degraded client against a mock accounts endpoint).
- Ansible: verify-role assertion exercised by `make test-from-scratch-deployment`
  is NOT needed — this is a value/assertion change inside the existing
  verification role, `make verify-pi` covers it.

## Comments

- 2026-07-12: Implemented as proposed. `SpotifyHealth` block on `/health`
  (`server.rs` + `http/status.rs`, populated via a new one-lock
  `SpotifyClient::health_snapshot()`); overall status stays 200 when degraded
  (test: `health_includes_spotify_block_and_degraded_does_not_flip_status` in
  `tests/http_tool_schemas.rs`). Verify assertion added to
  `deploy/ansible/roles/verification/tasks/main.yml`, prod-scoped via
  `spotify_mock_enabled`. Optional deeper token-events check (item 4) NOT done —
  largely obsoleted by the new self-heal reload (issue 03c): a post-restart box
  attempts a refresh lazily and now recovers from a delivered token by itself.
- 2026-07-18 (housekeeping sweep): DEPLOYED — the last Pi Ansible run was
  2026-07-14 21:15 (Loki journal trace), which postdates the fix commit
  (8cb01a1, 2026-07-12), so the `/health` spotify block and the prod verify
  assertion are live. Loki shows no spotify `degraded` lines since 2026-07-12
  and refresh tokens rotating + persisting normally. Direct `/health` probe
  was not run (prod SSH not authorised in that session); confidence is the
  deploy trace + quiet logs. This sub-issue can be closed.
