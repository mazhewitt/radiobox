## ADDED Requirements

### Requirement: Voice-initiated Spotify album and playlist playback

The orchestrator SHALL accept voice utterances of the form "play \<query\> on Spotify" (and natural variants) and respond by playing a Spotify album or playlist whose metadata best matches the query, on the household's kitchen-paired Spotify Connect receiver. Single-track playback is explicitly out of scope for this slice; the search SHALL be restricted to `album` and `playlist` result types.

#### Scenario: User asks to play an artist on Spotify

- **WHEN** the user utters "play the Beatles on Spotify"
- **THEN** the orchestrator searches Spotify for `albums` and `playlists` matching "the Beatles"
- **AND** picks the top-ranked result by Spotify popularity (tiebreak: prefer playlist)
- **AND** issues `PUT /v1/me/player/play` with the chosen context's `uri` and the librespot device's id
- **AND** the librespot container begins streaming the chosen album or playlist via ALSA
- **AND** no spoken confirmation is produced (the music itself is the ack)

#### Scenario: User asks to play a mood or genre on Spotify

- **WHEN** the user utters "put on some jazz on Spotify"
- **THEN** the scoped LLM extracts `query = "jazz"` (filler words and "on Spotify" stripped)
- **AND** the orchestrator searches albums + playlists for "jazz"
- **AND** plays the top-ranked match on the librespot device

#### Scenario: No matching content for a Spotify query

- **WHEN** the user utters "play something obscure that does not exist on Spotify"
- **AND** the Spotify search returns zero album or playlist results
- **THEN** the orchestrator does NOT start playback
- **AND** the orchestrator returns a spoken response: "I couldn't find anything for \<query\>."

#### Scenario: Single-track requests are not supported in this slice

- **WHEN** the user utters "play the song Imagine on Spotify"
- **THEN** the orchestrator's search is still restricted to album and playlist types
- **AND** the chosen context is an album (e.g. *Imagine*) or playlist, NOT a single track
- **AND** no `track`-typed `context_uri` is ever passed to `PUT /v1/me/player/play`

### Requirement: Spotify Connect receiver runs as a pinned-version librespot container outside the gluetun netns

The deployment SHALL run a librespot Quadlet container on the kitchen Pi (and on the UTM dev mirror) that advertises a Spotify Connect device named `Radiobox` on the LAN. The container SHALL:

- pin to a specific librespot image version (NOT track `latest`), so Spotify Connect protocol changes do not arrive uncoordinated;
- run with `--ipc=host` so its ALSA dmix shares the host's SysV SHM with the other audio sinks (mpv, piper, canned-confirm);
- use `--network host` so its zeroconf advertisement is visible to phones on the LAN;
- live outside the gluetun netns (Spotify is not geo-gated; UK egress would be wasteful and would couple Spotify reliability to gluetun's);
- emit audio to the same baked ALSA alias as the other Pi sinks, configured per host.

#### Scenario: librespot Quadlet ships pinned, with the required Podman flags

- **WHEN** the librespot container starts on the Pi via Quadlet
- **THEN** the `Image=` field references a specific version tag (e.g. `librespot:0.5.0`), not `latest`
- **AND** the container is launched with `--ipc=host` and `--network host`
- **AND** the container is NOT joined to the gluetun netns
- **AND** the container's ALSA backend points at the baked alias used by mpv/piper on that host

#### Scenario: librespot advertises a discoverable Connect device on the LAN

- **WHEN** the librespot container is healthy
- **AND** a phone signed into the kitchen Spotify account opens the Spotify app on the same LAN
- **THEN** "Radiobox" appears in the Spotify Connect device picker on the phone
- **AND** tapping "Radiobox" pairs the device to the kitchen account
- **AND** audio routes to the Pi's speaker

#### Scenario: First-boot pairing is documented as a deploy-side step, not code

- **WHEN** the operator runs `make deploy-pi` for the first time on a fresh Pi
- **THEN** the deploy documentation directs the operator to open the kitchen Spotify app on a phone and tap "Radiobox" in the Connect picker once
- **AND** subsequent boots of the librespot container do NOT require re-pairing
- **AND** there is no automated pairing handshake in the orchestrator or deploy code

### Requirement: Spotify Web API client is owned by the orchestrator, with PKCE-issued refresh token

The orchestrator SHALL host a Spotify Web API client in-process (Rust, reqwest-based). The client SHALL:

- load a refresh token from `/var/lib/radiobox/spotify-token.json` (file mode `0600`, orchestrator-UID-owned) at boot;
- perform an access-token refresh at boot to confirm credentials; enter a degraded state if the refresh fails;
- refresh on `401` responses and proactively when the access token has ≤5 minutes remaining;
- persist a new refresh token back to the same file if Spotify rotates it during refresh;
- gate concurrent refresh attempts with an internal `tokio::sync::Mutex`.

The refresh token SHALL be issued by a one-time bootstrap binary (`spotify-auth`, invoked via `make spotify-auth`) that drives the Authorization Code + PKCE flow with a `http://127.0.0.1:8888/callback` loopback redirect. No Spotify client secret SHALL be required, embedded, or stored.

#### Scenario: Bootstrap issues a refresh token via PKCE on the laptop

- **WHEN** an operator runs `make spotify-auth` on the laptop, signed into the kitchen Spotify account in the laptop browser
- **THEN** the bootstrap binary opens `https://accounts.spotify.com/authorize` with scopes `user-read-playback-state user-modify-playback-state user-read-currently-playing` and a PKCE code challenge
- **AND** captures the authorization code on the `http://127.0.0.1:8888/callback` loopback redirect
- **AND** exchanges the code for an access token and refresh token (no client secret involved)
- **AND** writes `{ refresh_token, client_id, obtained_at, scopes }` JSON to a target path (default `./spotify-token.json`)
- **AND** prints next-step guidance to scp the file to the Pi at `/var/lib/radiobox/spotify-token.json`

#### Scenario: Orchestrator boot validates the refresh token

- **WHEN** the orchestrator starts with `/var/lib/radiobox/spotify-token.json` present
- **THEN** the Spotify client performs an immediate refresh to obtain an access token
- **AND** logs success at INFO if the refresh returns 200
- **AND** enters a degraded state and logs WARN if the refresh returns a 4xx
- **AND** orchestrator boot does NOT abort on Spotify refresh failure (other skills remain available)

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

### Requirement: Spotify Connect device is addressed by name on every play

The Spotify client SHALL look up the librespot device by `name == "Radiobox"` via `GET /v1/me/player/devices` immediately before each `play_spotify` invocation. It SHALL NOT cache a `device_id` between invocations. If the device is found but inactive, the client SHALL first transfer playback via `PUT /v1/me/player` and then issue `PUT /v1/me/player/play`.

#### Scenario: Device lookup precedes every play

- **WHEN** the orchestrator dispatches `play_spotify(query)`
- **THEN** the Spotify client calls `GET /v1/me/player/devices` first
- **AND** picks the device whose `name == "Radiobox"`
- **AND** uses the returned `device_id` only for the play call about to follow
- **AND** discards the `device_id` after the play call completes

#### Scenario: Inactive device is transferred before play

- **WHEN** the Radiobox device exists in `/v1/me/player/devices` but has `is_active = false`
- **THEN** the client first issues `PUT /v1/me/player` with `{ "device_ids": ["<id>"] }`
- **AND** then issues `PUT /v1/me/player/play` with the chosen `context_uri` and the same `device_id`

#### Scenario: Device not found returns a spoken error

- **WHEN** `GET /v1/me/player/devices` returns a list that does not include a device named "Radiobox"
- **THEN** the orchestrator returns a spoken response: "The kitchen speaker isn't online for Spotify."
- **AND** no `PUT /v1/me/player/play` request is issued
