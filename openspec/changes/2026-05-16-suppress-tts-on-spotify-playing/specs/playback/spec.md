## REMOVED Requirements

### Requirement: now_playing reads from current_provider

**Reason**: The requirement specifies the provider-aware `now_playing` handler (BBC → resolver `/state`; Spotify → `/v1/me/player/currently-playing`) and the envelope shape, but does not specify spoken-confirmation behaviour. In practice `dispatch_spotify_now_playing` unconditionally speaks a TTS confirmation on every branch — including when Spotify is actively playing music. This causes two problems: (1) an intermittent `aplay: Device or resource busy` failure on UTM (the dev mirror) where librespot holds the ALSA `default` device exclusively and piper cannot open it simultaneously; (2) audible talkover on the user-perceptible answer (the song itself) even on the Pi, where dmix mixes cleanly. The requirement is replaced with a narrower one that preserves the provider-aware routing and envelope shape, and additionally specifies that the Spotify-Playing branch SHALL NOT speak a confirmation.

**Migration**: MCP and text clients see no change in the structured envelope (state, title, artist, source, position_s, duration_s remain). Clients that read the `tts` diagnostic to confirm a TTS attempt was made SHALL NOT assume a `tts` field on Spotify-Playing `now_playing` envelopes; the `tts` field is already conditional on TTS being enabled and reachable today, so no realistic client relies on its presence. The Spotify Idle branch, the spotify-API-blip Idle fallback, and the BBC branch still speak; only the Spotify-Playing branch is silenced.

## ADDED Requirements

### Requirement: now_playing reads from current_provider

The orchestrator's `now_playing` handler SHALL branch on `current_provider`. When `Spotify`, the handler SHALL call `GET /v1/me/player/currently-playing` on the Spotify Web API and map the response into the standard MCP envelope. When `Bbc`, the handler retains today's behaviour of reading from the resolver's `/state` endpoint.

The MCP envelope shape returned for Spotify-sourced now-playing SHALL include `state`, `title`, `position_s`, `duration_s`, and `source = "spotify"`. It SHALL NOT include a `stream_url` field (no URL is involved on the Spotify path).

When the Spotify branch returns `state = "playing"`, the orchestrator SHALL NOT speak a TTS confirmation and the response envelope SHALL NOT include a `tts` diagnostic for this turn. Rationale: the song itself is the user-perceptible answer to "what's playing"; spoken talkover is poor UX and, on UTM, additionally collides with librespot's exclusive ALSA-device hold. The Spotify Idle branch, the spotify-API-blip fallback-to-idle branch (which speaks "Nothing is playing." via `attach_idle_confirmation`), and the BBC branch retain their existing spoken-confirmation behaviour.

#### Scenario: now_playing while current provider is Spotify hits Spotify Web API

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the orchestrator calls `GET /v1/me/player/currently-playing`
- **AND** maps the response to `{ state, title, position_s, duration_s, source: "spotify" }`
- **AND** the envelope contains no `stream_url` field

#### Scenario: now_playing reports idle when Spotify is the provider but nothing is playing

- **WHEN** `current_provider == Spotify`
- **AND** Spotify's `/currently-playing` returns 204 (no content currently playing)
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the response is HTTP 200 with `result.state: "idle"`, `result.title: null`, `result.source: "spotify"`

#### Scenario: now_playing while current provider is Spotify and state is playing does not speak a confirmation

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client (or voice flow via `/listen`) requests `now_playing`
- **AND** Spotify's `/currently-playing` returns an active item with a title and artist
- **THEN** the response envelope contains `state: "playing"`, `title`, `artist`, `source: "spotify"`, `position_s`, and `duration_s`
- **AND** no TTS confirmation is dispatched for this turn
- **AND** the envelope contains no `tts` diagnostic field
- **AND** any in-flight Spotify playback continues without interruption from a spoken confirmation
