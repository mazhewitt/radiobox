## MODIFIED Requirements

### Requirement: Spotify Connect device is addressed by name on every play

The Spotify client SHALL look up the librespot device by `name == "Radiobox"` via `GET /v1/me/player/devices` immediately before each `play_spotify` invocation. It SHALL NOT cache a `device_id` between invocations. The client SHALL always issue `PUT /v1/me/player` with `{ "device_ids": ["<id>"], "play": false }` against the resolved device id before `PUT /v1/me/player/play`, regardless of the device list's reported `is_active`. The `is_active`-skips-transfer optimisation is removed because Spotify's `is_active` flag can drift from reality in multi-device households (a recently-paused phone can leave the Radiobox device reported as active while playback would route elsewhere).

#### Scenario: Device lookup precedes every play

- **WHEN** the orchestrator dispatches `play_spotify(query)`
- **THEN** the Spotify client calls `GET /v1/me/player/devices` first
- **AND** picks the device whose `name == "Radiobox"`
- **AND** uses the returned `device_id` only for the play call about to follow
- **AND** discards the `device_id` after the play call completes

#### Scenario: Transfer always precedes play, regardless of reported is_active

- **WHEN** the orchestrator dispatches `play_spotify(query)`
- **AND** the Radiobox device is present in `/v1/me/player/devices`
- **THEN** the client issues `PUT /v1/me/player` with `{ "device_ids": ["<id>"], "play": false }` against the resolved device id
- **AND** then issues `PUT /v1/me/player/play` with the chosen `context_uri` (or `uris`) and the same `device_id`
- **AND** the transfer call is issued whether the device reports `is_active = true` or `is_active = false`

#### Scenario: Forced-focus on another device still routes playback to Radiobox

- **GIVEN** the user's phone has Spotify open and is the most recently focused Connect device
- **AND** the Radiobox device is present in `/v1/me/player/devices`
- **WHEN** the orchestrator dispatches `play_spotify("the killers")`
- **THEN** the transfer call lands focus on the Radiobox device before the play call
- **AND** playback routes through the kitchen librespot container, not the phone

#### Scenario: Device not found returns a spoken error

- **WHEN** `GET /v1/me/player/devices` returns a list that does not include a device named "Radiobox"
- **THEN** the orchestrator returns a spoken response: "The kitchen speaker isn't online for Spotify."
- **AND** no `PUT /v1/me/player/play` request is issued
- **AND** no `PUT /v1/me/player` transfer request is issued

### Requirement: Spotify Web API client is owned by the orchestrator, with PKCE-issued refresh token

The orchestrator SHALL host a Spotify Web API client in-process (Rust, reqwest-based). The client SHALL:

- load a refresh token from `/var/lib/radiobox/spotify-token.json` (file mode `0600`, orchestrator-UID-owned) at boot;
- perform an access-token refresh at boot to confirm credentials; enter a degraded state if the refresh fails;
- refresh on `401` responses and proactively when the access token has ≤5 minutes remaining;
- persist a new refresh token back to the same file if Spotify rotates it during refresh;
- gate concurrent refresh attempts with an internal `tokio::sync::Mutex`.

The refresh token SHALL be issued by a one-time bootstrap binary (`spotify-auth`, invoked via `make spotify-auth`) that drives the Authorization Code + PKCE flow with a `http://127.0.0.1:8888/callback` loopback redirect. No Spotify client secret SHALL be required, embedded, or stored.

When the bootstrap is invoked with a Pi target (`--pi-host <user@host>`, or via `make spotify-auth PI_HOST=<user@host>`), the bootstrap SHALL deliver the token file to the production location on the Pi (`/var/lib/radiobox/spotify/spotify-token.json`, root-owned, mode `0600`) in a single command, without the operator needing to manually escalate privileges. The delivery SHALL stage the token to a user-writable path on the Pi (e.g. `/tmp/`), then `sudo install` it into place with the correct owner and mode, then remove the staging file. If the Pi-side `sudo install` step fails (e.g. no passwordless sudo for the operator), the bootstrap SHALL exit non-zero with a clear diagnostic.

The orchestrator's aggregator-init prompt-assembly path constructs a stub `SpotifyClient` purely so the aggregator's `LlmAggregate::from_skills` can call `system_prompt_fragment()` and `tool_subset()` on the `SpotifySkill`. This stub client is never dispatched against — real dispatch goes through the orchestrator's real Spotify client loaded from `/var/lib/radiobox/spotify-token.json`. The stub client SHALL NOT emit `WARN SpotifyClient degraded` (or equivalent boot-refresh-failure log lines) on construction, because its degraded-state is a tautology, not a signal. The real client's boot-refresh failure WARN remains in place so genuinely revoked tokens are still loud.

#### Scenario: Bootstrap issues a refresh token via PKCE on the laptop

- **WHEN** an operator runs `make spotify-auth` on the laptop, signed into the kitchen Spotify account in the laptop browser
- **THEN** the bootstrap binary opens `https://accounts.spotify.com/authorize` with scopes `user-read-playback-state user-modify-playback-state user-read-currently-playing` and a PKCE code challenge
- **AND** captures the authorization code on the `http://127.0.0.1:8888/callback` loopback redirect
- **AND** exchanges the code for an access token and refresh token (no client secret involved)
- **AND** writes `{ refresh_token, client_id, obtained_at, scopes }` JSON to a target path (default `./spotify-token.json`)

#### Scenario: Bootstrap with PI_HOST delivers the token into place in a single command

- **GIVEN** the operator's SSH user on the Pi has passwordless sudo for `install`
- **WHEN** the operator runs `make spotify-auth CLIENT_ID=<id> PI_HOST=<user@host>`
- **AND** the PKCE flow completes
- **THEN** the bootstrap stages the token to a user-writable path on the Pi (e.g. under `/tmp/`)
- **AND** runs `ssh <user@host> sudo install -o root -g root -m 600 <staged-path> /var/lib/radiobox/spotify/spotify-token.json`
- **AND** removes the staged file from the Pi after the install succeeds
- **AND** the operator does NOT need to run any additional `scp` or `ssh sudo` command manually

#### Scenario: Bootstrap with PI_HOST surfaces a clear error when sudo install fails

- **GIVEN** the operator's SSH user on the Pi does NOT have passwordless sudo for `install`
- **WHEN** the operator runs `make spotify-auth CLIENT_ID=<id> PI_HOST=<user@host>`
- **THEN** the `sudo install` step prompts for the sudo password (acceptable interactive behaviour) OR exits non-zero
- **AND** the bootstrap exits non-zero with a clear diagnostic identifying which step failed (`sudo install` vs `scp`)
- **AND** the staged file on the Pi (if present) is left in place for the operator to inspect

#### Scenario: Orchestrator boot validates the refresh token

- **WHEN** the orchestrator starts with `/var/lib/radiobox/spotify-token.json` present
- **THEN** the Spotify client performs an immediate refresh to obtain an access token
- **AND** logs success at INFO if the refresh returns 200
- **AND** enters a degraded state and logs WARN if the refresh returns a 4xx
- **AND** orchestrator boot does NOT abort on Spotify refresh failure (other skills remain available)

#### Scenario: Aggregator-init stub SpotifyClient does not emit degraded warnings

- **WHEN** the orchestrator boots and `build_llm_aggregate` constructs the stub `SpotifyClient` used for prompt assembly
- **THEN** no `WARN spotify: SpotifyClient degraded` (or equivalent boot-refresh-failure log line) is emitted by that stub's construction
- **AND** the boot log shows at most one degraded-state WARN per orchestrator boot, and only when the real `/var/lib/radiobox/spotify-token.json` refresh actually failed
- **AND** the stub still successfully supplies `system_prompt_fragment` and `tool_subset` to the aggregator

#### Scenario: Refresh token rotation is persisted

- **WHEN** a refresh response includes a new `refresh_token` field
- **THEN** the orchestrator writes the new token to `/var/lib/radiobox/spotify-token.json` (atomic rename) with mode `0600`
- **AND** subsequent refreshes use the rotated token

#### Scenario: Degraded state produces a spoken error on Spotify utterance

- **WHEN** the orchestrator is in the Spotify-unauthorised degraded state
- **AND** the user utters "play the Beatles on Spotify"
- **THEN** the orchestrator returns a spoken response: "Sorry, Spotify isn't authorised right now."
- **AND** no Spotify Web API call is attempted
- **AND** the activations record marks `route_path = claimed`, `skill = spotify`, `outcome = degraded`
