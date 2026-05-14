## 1. Spotify app registration (manual prereq)

- [ ] 1.1 Register a Spotify developer app under the kitchen Spotify account at https://developer.spotify.com/dashboard
- [ ] 1.2 Add `http://127.0.0.1:8888/callback` as a redirect URI in the app settings
- [ ] 1.3 Record `client_id` in a secure note (no secret needed — PKCE flow)

## 2. OAuth bootstrap binary (laptop, one-time tool)

- [ ] 2.1 Add a `spotify-auth` bin target under `crates/radiobox-orchestrator/` (or examples/), wired to a new `make spotify-auth` target with `CLIENT_ID` env passthrough
- [ ] 2.2 Implement the PKCE Authorization Code flow: generate code_verifier + code_challenge; open the user's browser to `accounts.spotify.com/authorize` with scopes `user-read-playback-state user-modify-playback-state user-read-currently-playing`
- [ ] 2.3 Spin up a one-shot `http://127.0.0.1:8888/callback` listener; capture the `code` from the redirect
- [ ] 2.4 Exchange code → `access_token` + `refresh_token` via `POST /api/token`
- [ ] 2.5 Persist `{ refresh_token, client_id, obtained_at, scopes }` JSON to `./spotify-token.json` (default path; CLI flag overridable)
- [ ] 2.6 Print scp guidance for the Pi target; optionally accept `--pi-host` to perform the scp inline
- [ ] 2.7 Smoke-test: run `make spotify-auth` end-to-end on the laptop; confirm token file is written and re-running is idempotent

## 3. SpotifyClient module (orchestrator) — `crates/radiobox-orchestrator/src/spotify/`

- [ ] 3.1 Add `crates/radiobox-orchestrator/src/spotify/mod.rs` skeleton: `SpotifyClient`, `Provider` enum, error type `SpotifyError`
- [ ] 3.2 Load `/var/lib/radiobox/spotify-token.json` at construction; surface a `Degraded { reason }` variant if missing or malformed
- [ ] 3.3 Implement `refresh()` against `POST /api/token` (refresh_token grant, no client_secret); wrap with `tokio::sync::Mutex` to gate concurrent refresh
- [ ] 3.4 Implement automatic refresh on `401` and on access-token expiry (refresh when ≤5 minutes remain)
- [ ] 3.5 If a refresh response contains a new `refresh_token`, atomic-rename-write it back to `spotify-token.json` (mode 0600)
- [ ] 3.6 Implement `lookup_device_by_name(name)`: `GET /v1/me/player/devices`, filter by `name == "Radiobox"`, return `Option<DeviceInfo { id, is_active }>`
- [ ] 3.7 Implement `search_album_or_playlist(query)`: `GET /v1/search?type=album,playlist&q=...&limit=10`; rank by popularity (tiebreak: prefer playlist); return `Option<SearchResult { uri, name, kind }>`
- [ ] 3.8 Implement `play_context(context_uri, device_id)`: transfer first if `is_active == false` (`PUT /v1/me/player` with `device_ids`), then `PUT /v1/me/player/play` with `context_uri`
- [ ] 3.9 Implement `pause()` and `resume()` against `/me/player/pause` and `/me/player/play`
- [ ] 3.10 Implement `currently_playing()` against `GET /v1/me/player/currently-playing`, mapping 204 → `Idle`
- [ ] 3.11 Unit-test ranking (popularity tiebreak), token rotation persistence, and `Degraded` propagation with reqwest mock or a `MockTransport`

## 4. SpotifySkill (orchestrator) — `crates/radiobox-orchestrator/src/skills/spotify.rs`

- [ ] 4.1 Add `SpotifySkill` implementing the `Skill` trait; `id() = "spotify"`
- [ ] 4.2 `claim()` returns `Some(claim)` iff utterance matches `\bspotify\b` (case-insensitive, word-bounded); no further parsing
- [ ] 4.3 Add `SPOTIFY_SCOPED_SYSTEM_PROMPT` constant: instruct LLM to extract a clean search query, prefer album/playlist phrasing, strip "on spotify" and filler words, never respond with prose; universal preamble only — no cross-skill rules
- [ ] 4.4 Implement `dispatch()`: scoped LLM call on warm `gemma4:e4b` chat surface with tools `[play_spotify]`; on tool-call, invoke `play_spotify_tool_handler`
- [ ] 4.5 Implement `play_spotify_tool_handler(query)`: validate non-empty query; call `SpotifyClient::search_album_or_playlist` then `play_context`; on success, write `current_provider = Spotify`
- [ ] 4.6 Failure-mode handling per D7: degraded → "Sorry, Spotify isn't authorised right now"; zero search results → "I couldn't find anything for <query>"; device not found → "The kitchen speaker isn't online for Spotify"; 5xx → generic "Sorry, Spotify isn't reachable right now"
- [ ] 4.7 Unit tests: tool list is exactly `[play_spotify]`; scoped prompt contains no cross-skill rule names (`playback_control`, `start_timer`, `add_to_shopping_list`, etc.); claim regex matches representative utterances; query extraction tests with a mocked LLM
- [ ] 4.8 Register `SpotifySkill` in `server.rs` regex-claim set (NOT in the picker-advertised set; aggregator tool list does NOT include `play_spotify`)

## 5. Shared `current_provider` state

- [ ] 5.1 Add `Provider { Bbc, Spotify }` enum in shared crate (or orchestrator state module)
- [ ] 5.2 Add `current_provider: Arc<RwLock<Provider>>` to orchestrator `AppState`; initial value `Bbc`
- [ ] 5.3 Wire BBC dispatch success paths (live-station claim, scoped BBC dispatch) to write `Bbc`
- [ ] 5.4 Wire `SpotifySkill::dispatch` success path to write `Spotify`
- [ ] 5.5 Surface `current_provider` on every activations-buffer entry alongside `route_path`
- [ ] 5.6 Unit-test: BBC success switches, Spotify success switches, pause does NOT switch, restart returns to BBC

## 6. Provider-aware playback_control

- [ ] 6.1 Modify `playback_control` handler to branch on `*state.current_provider.read().await`
- [ ] 6.2 `Provider::Bbc` branch retains today's resolver delegation (no behavioural change for BBC)
- [ ] 6.3 `Provider::Spotify` branch maps `pause` and `stop` to `SpotifyClient::pause`, `resume` to `SpotifyClient::resume`
- [ ] 6.4 Map Spotify 404 (no active device) to the spoken error "The kitchen speaker isn't online for Spotify"
- [ ] 6.5 Map Spotify 503 / 5xx to typed envelope errors per the mcp-tool-surface error table
- [ ] 6.6 Unit tests: each branch hits the right backend with the right mock setup

## 7. Provider-aware now_playing

- [ ] 7.1 Modify `now_playing` handler to branch on `current_provider`
- [ ] 7.2 `Provider::Bbc` branch retains today's resolver-`/state` mapping (source: tier1/tier2/tier3)
- [ ] 7.3 `Provider::Spotify` branch calls `SpotifyClient::currently_playing`; map response to `{ state, title, position_s, duration_s, source: "spotify" }`; 204 → idle
- [ ] 7.4 Extend `result.source` enum documentation/comment to include `"spotify"`
- [ ] 7.5 Unit tests: BBC branch unchanged; Spotify branch maps playing/idle correctly; no `stream_url` field ever appears

## 8. play_spotify MCP HTTP endpoint

- [ ] 8.1 Add `POST /mcp/tools/play_spotify` handler routing through `SpotifySkill::play_spotify_tool_handler`
- [ ] 8.2 Validate body shape `{ query: string, heard_text: string }`; empty/whitespace query → HTTP 400 `validation`
- [ ] 8.3 Success envelope: `{ context_type, context_uri, context_name, device_name, state }`; no `stream_url`
- [ ] 8.4 Error envelope mappings: degraded → 503 `spotify_unauthorised`; Web API 503 → 503 `spotify_unreachable`; Web API 5xx → 502 `spotify_play_failed`
- [ ] 8.5 Add `play_spotify` to the canonical tool-schema array served by `GET /mcp/tools`; verify byte-identical with the voice-bridge schemas
- [ ] 8.6 Integration test: end-to-end against the orchestrator with a mocked Spotify Web API

## 9. librespot Quadlet container (vm)

- [ ] 9.1 Create `deploy/ansible/.../librespot.container.j2` with `Image=`, `ContainerName=radiobox-librespot`, `PodmanArgs=--ipc=host`, `Network=host`, and the `librespot --name Radiobox --backend alsa --device ${ALSA_DEVICE} --bitrate 320 --disable-audio-cache --enable-volume-normalisation --initial-volume 60` exec line
- [ ] 9.2 Pin librespot image to a specific version tag in the Quadlet (NOT `latest`); record the chosen tag in `design/DESIGN.md` deploy notes
- [ ] 9.3 Wire the Ansible role to template the unit, install to `/etc/containers/systemd/`, run `systemctl daemon-reload`, and enable+start the container
- [ ] 9.4 Configure the baked ALSA alias env var per host (Pi vs UTM) so librespot uses the same sink as mpv/piper
- [ ] 9.5 Smoke on UTM via `make deploy-utm`: librespot starts, advertises "Radiobox" on the LAN (check via `avahi-browse -t -r _spotify-connect._tcp` from another VM/host)
- [ ] 9.6 Document the one-time phone-pairing step in `deploy/README.md` "First boot" section
- [ ] 9.7 Add to `make test-from-scratch-deployment` regression set (per CLAUDE.md gating)

## 10. Voice fixtures and eval matrix

- [x] 10.1 Recorded WAVs already added under `sounds/`: `play-charli-xcx-on-spotify`, `hey-jarvis-play-charli-xcx-on-spotify`, `play-a-ha-on-spotify`, `play-the-weeknd-on-spotify`, `play-daily-mix-one-on-spotify`, `play-release-radar-on-spotify`, `play-the-playlist-called-daily-mix-2-on-spotify`, `hey-jarvis-play-spotify` (8 total)
- [x] 10.2 `sounds/manifest.toml` Spotify section landed (entries map to `play_spotify` with expected `entity` = search query; `hey-jarvis-play-spotify.wav` marked `expect_unresolved = true`)
- [x] 10.3 `sounds/PHRASES.md` Spotify section landed
- [ ] 10.4 Wire the 7 resolvable Spotify entries into `crates/radiobox-orchestrator/tests/level4_e2e.rs` golden set; assert `(tool, entity) == ("play_spotify", expected_query)` against the offline pipeline (mocked LLM tool-call, no live Spotify call)
- [ ] 10.5 Wire `hey-jarvis-play-spotify.wav` into the unresolvable / negative-case section of `level4_e2e.rs`; assert HTTP 400 `validation` envelope OR no tool call (per the edge-case spec scenario)
- [ ] 10.6 `radiobox-voice` eval (`make eval-voice` or equivalent): confirm transcripts match `transcript` field within tolerance for all 8 WAVs against the chosen ASR engine
- [ ] 10.7 No `picker_aug.csv` entries are added (Spotify is regex-claimed, never picker-routed; per `project_spotify_disambiguation`)
- [ ] 10.8 If a routing-matrix eval like S3.6's exists for new content-provider skills, run an Arm-comparison with vs without Spotify advertised (sanity check that adding the regex-claim skill doesn't perturb BBC routing accuracy); persist results under this change's directory

## 11. End-to-end smoke

- [ ] 11.1 UTM smoke: deploy full stack, run `make spotify-auth` against a test app + kitchen account, scp token to UTM, restart orchestrator, post `sounds/play-charli-xcx-on-spotify.wav` (or similar) to orchestrator `/listen`, confirm audible playback
- [ ] 11.2 UTM smoke: post `sounds/stop.wav`, confirm Spotify pauses; post `sounds/whats-playing.wav`, confirm Spotify metadata returns (state, title, source=spotify)
- [ ] 11.3 UTM smoke: post `sounds/play-radio-4.wav`, confirm BBC plays AND `current_provider` flips back to BBC; subsequent `sounds/stop.wav` hits resolver
- [ ] 11.4 UTM smoke unresolvable case: post `sounds/hey-jarvis-play-spotify.wav`, confirm orchestrator returns validation error OR silent no-tool-call (not a spurious play)
- [ ] 11.5 Pi deploy via `make deploy-pi`; one-time phone-pair Radiobox in Spotify Connect picker
- [ ] 11.6 Pi smoke: same five flows as 11.1–11.4; verify activations buffer records `current_provider` correctly

## 12. Documentation & roadmap

- [ ] 12.1 Update `design/ROADMAP.md` S4 entry: mark DONE; record chosen shape (librespot in own container, Web API client in orchestrator, album/playlist MVP); note explicit non-goals deferred
- [ ] 12.2 Update `design/DESIGN.md` Skills section: add Spotify alongside BBC; include the sequence diagram from design.md
- [ ] 12.3 Update `design/DESIGN.md` deploy section: librespot container + `--ipc=host` rationale + version pin policy
- [ ] 12.4 Add deploy doc section for the OAuth bootstrap + one-time pairing flow
- [ ] 12.5 Close any related `.scratch/` issues; add a follow-up file for the deferred items (single tracks, skip/next, volume) so they're trackable

## 13. Follow-ups to consider after ship

- [ ] 13.1 Observe activations buffer for query-extraction misfires (LLM picking awkward queries); tighten `SPOTIFY_SCOPED_SYSTEM_PROMPT` iteratively if real failures appear
- [ ] 13.2 Measure first-play cold latency (token refresh + librespot wake); if uncomfortable, add a 4-minute keep-alive ping against `GET /v1/me/player/devices` (cheap), same pattern as Ollama keep-alive
- [ ] 13.3 Decide on the resolved open question: do we pass `play: true` on the `PUT /v1/me/player` transfer, or rely on the subsequent `play` call? (spike at implementation time, pick whichever works in one round-trip)
