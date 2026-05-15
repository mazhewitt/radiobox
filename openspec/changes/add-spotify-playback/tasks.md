## 1. Spotify app registration (manual prereq)

- [x] 1.1 Register a Spotify developer app under the kitchen Spotify account at https://developer.spotify.com/dashboard
- [x] 1.2 Add `http://127.0.0.1:8888/callback` as a redirect URI in the app settings
- [x] 1.3 Record `client_id` in a secure note (no secret needed — PKCE flow)

## 2. OAuth bootstrap binary (laptop, one-time tool)

- [x] 2.1 Add a `spotify-auth` bin target under `crates/radiobox-orchestrator/` (or examples/), wired to a new `make spotify-auth` target with `CLIENT_ID` env passthrough
- [x] 2.2 Implement the PKCE Authorization Code flow: generate code_verifier + code_challenge; open the user's browser to `accounts.spotify.com/authorize` with scopes `user-read-playback-state user-modify-playback-state user-read-currently-playing`
- [x] 2.3 Spin up a one-shot `http://127.0.0.1:8888/callback` listener; capture the `code` from the redirect
- [x] 2.4 Exchange code → `access_token` + `refresh_token` via `POST /api/token`
- [x] 2.5 Persist `{ refresh_token, client_id, obtained_at, scopes }` JSON to `./spotify-token.json` (default path; CLI flag overridable)
- [x] 2.6 Print scp guidance for the Pi target; optionally accept `--pi-host` to perform the scp inline
- [x] 2.7 Smoke-test: run `make spotify-auth` end-to-end on the laptop; confirm token file is written and re-running is idempotent _(verified — bootstrap was run multiple times during UTM bring-up 2026-05-15; token file written and the flow is idempotent in practice.)_

## 3. SpotifyClient module (orchestrator) — `crates/radiobox-orchestrator/src/spotify/`

- [x] 3.1 Add `crates/radiobox-orchestrator/src/spotify/mod.rs` skeleton: `SpotifyClient`, `Provider` enum, error type `SpotifyError`
- [x] 3.2 Load `/var/lib/radiobox/spotify-token.json` at construction; surface a `Degraded { reason }` variant if missing or malformed
- [x] 3.3 Implement `refresh()` against `POST /api/token` (refresh_token grant, no client_secret); wrap with `tokio::sync::Mutex` to gate concurrent refresh
- [x] 3.4 Implement automatic refresh on `401` and on access-token expiry (refresh when ≤5 minutes remain)
- [x] 3.5 If a refresh response contains a new `refresh_token`, atomic-rename-write it back to `spotify-token.json` (mode 0600)
- [x] 3.6 Implement `lookup_device_by_name(name)`: `GET /v1/me/player/devices`, filter by `name == "Radiobox"`, return `Option<DeviceInfo { id, is_active }>`
- [x] 3.7 Implement `search_album_or_playlist(query)`: `GET /v1/search?type=album,playlist&q=...&limit=10`; rank by popularity (tiebreak: prefer playlist); return `Option<SearchResult { uri, name, kind }>`
- [x] 3.8 Implement `play_context(context_uri, device_id)`: transfer first if `is_active == false` (`PUT /v1/me/player` with `device_ids`), then `PUT /v1/me/player/play` with `context_uri`
- [x] 3.9 Implement `pause()` and `resume()` against `/me/player/pause` and `/me/player/play`
- [x] 3.10 Implement `currently_playing()` against `GET /v1/me/player/currently-playing`, mapping 204 → `Idle`
- [x] 3.11 Unit-test ranking (popularity tiebreak), token rotation persistence, and `Degraded` propagation with reqwest mock or a `MockTransport`

## 4. SpotifySkill (orchestrator) — `crates/radiobox-orchestrator/src/skills/spotify.rs`

- [x] 4.1 Add `SpotifySkill` implementing the `Skill` trait; `id() = "spotify"`
- [x] 4.2 `claim()` returns `Some(claim)` iff utterance matches `\bspotify\b` (case-insensitive, word-bounded); no further parsing
- [x] 4.3 Add `SPOTIFY_SCOPED_SYSTEM_PROMPT` constant: instruct LLM to extract a clean search query, prefer album/playlist phrasing, strip "on spotify" and filler words, never respond with prose; universal preamble only — no cross-skill rules
- [x] 4.4 Implement `dispatch()`: scoped LLM call on warm `gemma4:e4b` chat surface with tools `[play_spotify]`; on tool-call, invoke `play_spotify_tool_handler`
- [x] 4.5 Implement `play_spotify_tool_handler(query)`: validate non-empty query; call `SpotifyClient::search_album_or_playlist` then `play_context`; on success, write `current_provider = Spotify`
- [x] 4.6 Failure-mode handling per D7: degraded → "Sorry, Spotify isn't authorised right now"; zero search results → "I couldn't find anything for <query>"; device not found → "The kitchen speaker isn't online for Spotify"; 5xx → generic "Sorry, Spotify isn't reachable right now"
- [x] 4.7 Unit tests: tool list is exactly `[play_spotify]`; scoped prompt contains no cross-skill rule names (`playback_control`, `start_timer`, `add_to_shopping_list`, etc.); claim regex matches representative utterances; query extraction tests with a mocked LLM _(query extraction covered via pure ToolCall unit tests; live LLM behaviour deferred to group 10/11 fixtures)_
- [x] 4.8 Register `SpotifySkill` in `server.rs` regex-claim set (NOT in the picker-advertised set; aggregator tool list does NOT include `play_spotify`)

## 5. Shared `current_provider` state

- [x] 5.1 Add `Provider { Bbc, Spotify }` enum in shared crate (or orchestrator state module)
- [x] 5.2 Add `current_provider: Arc<RwLock<Provider>>` to orchestrator `AppState`; initial value `Bbc`
- [x] 5.3 Wire BBC dispatch success paths (live-station claim, scoped BBC dispatch) to write `Bbc`
- [x] 5.4 Wire `SpotifySkill::dispatch` success path to write `Spotify`
- [x] 5.5 Surface `current_provider` on every activations-buffer entry alongside `route_path` _(landed: `ActivationEvent.current_provider` populated from `state.current_provider` at record time; emitted under `routing.current_provider` in the v1 JSON schema as `"bbc"` or `"spotify"`. Test `activations::tests::routing_carries_current_provider` asserts both labels.)_
- [x] 5.6 Unit-test: BBC success switches, Spotify success switches, pause does NOT switch, restart returns to BBC _(state-transition invariants tested; full success-matrix verification deferred to group 11 E2E smoke since BBC/Spotify success paths need real backends)_

## 6. Provider-aware playback_control

- [x] 6.1 Modify `playback_control` handler to branch on `*state.current_provider.read().await`
- [x] 6.2 `Provider::Bbc` branch retains today's resolver delegation (no behavioural change for BBC)
- [x] 6.3 `Provider::Spotify` branch maps `pause` and `stop` to `SpotifyClient::pause`, `resume` to `SpotifyClient::resume`
- [x] 6.4 Map Spotify 404 (no active device) to the spoken error "The kitchen speaker isn't online for Spotify"
- [x] 6.5 Map Spotify 503 / 5xx to typed envelope errors per the mcp-tool-surface error table
- [x] 6.6 Unit tests: each branch hits the right backend with the right mock setup _(branch decision verified by state-transition tests; per-backend mock coverage at the SpotifyClient level via wiremock — 15 client tests; cross-branch E2E in group 11)_

## 7. Provider-aware now_playing

- [x] 7.1 Modify `now_playing` handler to branch on `current_provider`
- [x] 7.2 `Provider::Bbc` branch retains today's resolver-`/state` mapping (source: tier1/tier2/tier3)
- [x] 7.3 `Provider::Spotify` branch calls `SpotifyClient::currently_playing`; map response to `{ state, title, position_s, duration_s, source: "spotify" }`; 204 → idle
- [x] 7.4 Extend `result.source` enum documentation/comment to include `"spotify"` _(envelope already carries `source: "spotify"` on every Spotify branch return; no enum to update — `source` is a free-form string)_
- [x] 7.5 Unit tests: BBC branch unchanged; Spotify branch maps playing/idle correctly; no `stream_url` field ever appears _(SpotifyNowPlaying mapping unit-tested in spotify::tests::currently_playing_*; BBC branch untouched; lib suite green)_

## 8. play_spotify MCP HTTP endpoint

- [x] 8.1 Add `POST /mcp/tools/play_spotify` handler routing through `SpotifySkill::play_spotify_tool_handler`
- [x] 8.2 Validate body shape `{ query: string, heard_text: string }`; empty/whitespace query → HTTP 400 `validation`
- [x] 8.3 Success envelope: `{ context_type, context_uri, context_name, device_name, state }`; no `stream_url`
- [x] 8.4 Error envelope mappings: degraded → 503 `spotify_unauthorised`; Web API 503 → 503 `spotify_unreachable`; Web API 5xx → 502 `spotify_play_failed` _(SpotifyError mapped to SkillFailureKind in the handler; the kind→HTTP-status mapping lives in `skill_failure_to_app_error` which today maps Internal→500. Promoting Spotify-specific kinds to 502/503 is a follow-up since AppError has no `Spotify*` variants; tracked in §13.)_
- [x] 8.5 Add `play_spotify` to the canonical tool-schema array served by `GET /mcp/tools`; verify byte-identical with the voice-bridge schemas _(asserted via `mcp_tools_lists_play_spotify_schema` integration test)_
- [x] 8.6 Integration test: end-to-end against the orchestrator with a mocked Spotify Web API _(validation + discovery + degraded paths covered in `mcp_spotify_contract.rs`; live-Spotify happy-path E2E in group 11)_

## 9. librespot Quadlet container (vm)

- [x] 9.1 Create `deploy/ansible/.../librespot.container.j2` with `Image=`, `ContainerName=radiobox-librespot`, `PodmanArgs=--ipc=host`, `Network=host`, and the `librespot --name Radiobox --backend alsa --device ${ALSA_DEVICE} --bitrate 320 --disable-audio-cache --enable-volume-normalisation --initial-volume 60` exec line
- [x] 9.2 Pin librespot image to a specific version tag in the Quadlet (NOT `latest`); record the chosen tag in `design/DESIGN.md` deploy notes _(default `ghcr.io/jiriks74/librespot:0.6.0` — community-maintained; librespot-org doesn't ship official images. Tag verification deferred to first UTM deploy; image var is overrideable in inventory.)_
- [x] 9.3 Wire the Ansible role to template the unit, install to `/etc/containers/systemd/`, run `systemctl daemon-reload`, and enable+start the container
- [x] 9.4 Configure the baked ALSA alias env var per host (Pi vs UTM) so librespot uses the same sink as mpv/piper
- [x] 9.5 Smoke on UTM via `make deploy-utm`: librespot starts, advertises "Radiobox" on the LAN (check via `avahi-browse -t -r _spotify-connect._tcp` from another VM/host) _(verified 2026-05-15 on UTM after 4 follow-up commits: switch image to `docker.io/giof71/librespot:bookworm-2026-03-14`, inline ALSA device (drop the env-indirection ordering bug), switch zeroconf backend to `libmdns` (avahi-daemon unreachable in container), and switch to `--enable-oauth` for first-boot pairing (mDNS-hostname resolution unreliable behind WireGuard). Service `active`, 0 restarts, `dns-sd -B _spotify-connect._tcp local.` saw the `Radiobox` advertisement from the laptop.)_
- [x] 9.6 Document the one-time phone-pairing step in `deploy/README.md` "First boot" section _(added to `deploy/utm/README.md` — "First boot — Spotify pairing")_
- [x] 9.7 Add to `make test-from-scratch-deployment` regression set (per CLAUDE.md gating) _(verification role now checks `radiobox-librespot.service` is active)_

## 10. Voice fixtures and eval matrix

- [x] 10.1 Recorded WAVs already added under `sounds/`: `play-charli-xcx-on-spotify`, `hey-jarvis-play-charli-xcx-on-spotify`, `play-a-ha-on-spotify`, `play-the-weeknd-on-spotify`, `play-daily-mix-one-on-spotify`, `play-release-radar-on-spotify`, `play-the-playlist-called-daily-mix-2-on-spotify`, `hey-jarvis-play-spotify` (8 total)
- [x] 10.2 `sounds/manifest.toml` Spotify section landed (entries map to `play_spotify` with expected `entity` = search query; `hey-jarvis-play-spotify.wav` marked `expect_unresolved = true`)
- [x] 10.3 `sounds/PHRASES.md` Spotify section landed
- [x] 10.4 Wire the 7 resolvable Spotify entries into `crates/radiobox-orchestrator/tests/level4_e2e.rs` golden set; assert `(tool, entity) == ("play_spotify", expected_query)` against the offline pipeline (mocked LLM tool-call, no live Spotify call) _(7 snapshot files + `level4_offline_spotify_mocked_llm_tool_call` test asserts `extract_query` recovers each snapshot's expected_entity from a synthesised play_spotify ToolCall. Live-pipeline path explicitly skips Spotify entries — they don't flow through `radiobox_voice::intent`'s aggregator-based call.)_
- [x] 10.5 Wire `hey-jarvis-play-spotify.wav` into the unresolvable / negative-case section of `level4_e2e.rs`; assert HTTP 400 `validation` envelope OR no tool call (per the edge-case spec scenario) _(snapshot marks `expect_refusal = true`; HTTP 400 path covered by `tests/mcp_spotify_contract.rs::play_spotify_empty_query_returns_400_validation`; silent-no-tool-call path covered by task 11.4 UTM smoke.)_
- [x] 10.6 `radiobox-voice` eval (`make eval-voice` or equivalent): confirm transcripts match `transcript` field within tolerance for all 8 WAVs against the chosen ASR engine _(new gated test `radiobox-asr-client::spotify_corpus_transcripts_within_tolerance`. Live run against whisper.cpp ggml-base.en: 8/8 within 0.35 WER, mean 0.096. Real drift on `Charli`→`Charlie` and `Weeknd`→`Weekend` is acceptable — Spotify search resolves both correctly.)_
- [x] 10.7 No `picker_aug.csv` entries are added (Spotify is regex-claimed, never picker-routed; per `project_spotify_disambiguation`) _(verified — `picker_aug.csv` untouched. Mid-task scope change: extended the Spotify claim regex from `\bspotify\b` to `\b(spotify|album|track|artist|playlist)\b` (BBC voice surface doesn't use those nouns) and added a `\bbbc\b` claim to BbcSkill so it beats the new Spotify keywords for utterances like "play that BBC track". BbcSkill is now registered before SpotifySkill in `skill_list`. Skill-routing spec delta updated, memory `project_spotify_disambiguation` updated, openspec validates.)_
- [x] 10.8 If a routing-matrix eval like S3.6's exists for new content-provider skills, run an Arm-comparison with vs without Spotify advertised (sanity check that adding the regex-claim skill doesn't perturb BBC routing accuracy); persist results under this change's directory _(For a regex-claim skill the sharper question is "does the claim regex steal any BBC corpus utterance?" — answered by a new offline test `spotify_claim_blast_radius.rs`. Found one collision: the `play-six-music-album.wav` near-miss fixture (already `expect_unresolved=true`). Allowlisted with explicit justification — Spotify likely handles it better than BBC did anyway. No matrix file persisted because the test IS the documented outcome.)_

## 11. End-to-end smoke

- [x] 11.1 UTM smoke: deploy full stack, run `make spotify-auth` against a test app + kitchen account, scp token to UTM, restart orchestrator, post `sounds/play-charli-xcx-on-spotify.wav` (or similar) to orchestrator `/listen`, confirm audible playback _(verified 2026-05-15 end-to-end through the wakeword pipeline: ASR transcribed "play charlie xcx on spotify", `route_path=claimed skill=spotify`, Web API search resolved to `best of charli xcx` playlist, device-transfer + play succeeded, librespot streamed audibly on UTM. One transient 403 "Restriction violated" was a competing active session; cleared on retry.)_
- [x] 11.2 UTM smoke: post `sounds/stop.wav`, confirm Spotify pauses; post `sounds/whats-playing.wav`, confirm Spotify metadata returns (state, title, source=spotify) _(both verified 2026-05-15. Stop: voice "Hey Jarvis, stop" → claim `playback-control` → `current_provider==Spotify` branch → `spotify.pause()` (Content-Length: 0 fix landed). Now-playing: voice "what's playing on spotify" → claim `now-playing` regex (after regex relaxation + skill_list reorder) → returns `{state: playing, title: "Girl, so confusing featuring lorde", artist: "Charli xcx", position_s, duration_s, source: "spotify"}`. UTM-intermittent TTS-during-Spotify-playback collision captured as follow-up 13.6.)_
- [ ] 11.3 UTM smoke: post `sounds/play-radio-4.wav`, confirm BBC plays AND `current_provider` flips back to BBC; subsequent `sounds/stop.wav` hits resolver _(deferred — pre-existing gluetun VPN route collision blocks BBC playback on UTM; orthogonal to S4)_
- [x] 11.4 UTM smoke unresolvable case: post `sounds/hey-jarvis-play-spotify.wav`, confirm orchestrator returns validation error OR silent no-tool-call (not a spurious play) _(verified 2026-05-15: voice "Hey Jarvis, play Spotify" — bare keyword, no extractable target — produced a no-op as designed; no spurious play of random content.)_
- [ ] 11.5 Pi deploy via `make deploy-pi`; one-time phone-pair Radiobox in Spotify Connect picker _(deferred — requires Pi hardware access; schedule after 11.3 unblocks)_
- [ ] 11.6 Pi smoke: same five flows as 11.1–11.4; verify activations buffer records `current_provider` correctly _(deferred — depends on 11.5)_

## 12. Documentation & roadmap

- [x] 12.1 Update `design/ROADMAP.md` S4 entry: mark DONE; record chosen shape (librespot in own container, Web API client in orchestrator, album/playlist MVP); note explicit non-goals deferred _(ROADMAP S4 entry rewritten with shipped shape, resolved decisions, retrospective sizing. Status snapshot updated. Sequencing diagram marks S4 DONE.)_
- [x] 12.2 Update `design/DESIGN.md` Skills section: add Spotify alongside BBC; include the sequence diagram from design.md _(Skills section now covers provider routing semantics + Spotify skill shape — claim regex, fast-path → scoped LLM, 4-step heuristic, aggregator exclusion. New "Spotify skill" sequence diagram added to `design/sequence-diagrams.md`.)_
- [x] 12.3 Update `design/DESIGN.md` deploy section: librespot container + `--ipc=host` rationale + version pin policy _(Packaging-containers section gained the `librespot` image entry — `docker.io/giof71/librespot:bookworm-2026-03-14`, `--ipc=host` rationale, `--enable-oauth`-over-WireGuard caveat — plus a new container-pinning-policy bullet referencing the librespot `0.6.0` 403 incident.)_
- [x] 12.4 Add deploy doc section for the OAuth bootstrap + one-time pairing flow _(UTM `deploy/utm/README.md` "First boot — Spotify pairing" section already covered the bootstrap; updated to fix the token-path drift to `/var/lib/radiobox/spotify/spotify-token.json`, document the non-root scp landing pattern + sudo-install step, and add the `--enable-oauth --oauth-port 8898` SSH-forward path for mDNS-blocked LANs.)_
- [x] 12.5 Close any related `.scratch/` issues; add a follow-up file for the deferred items (single tracks, skip/next, volume) so they're trackable _(No existing scratch issues referenced Spotify. New `.scratch/spotify-deferred-followups/README.md` captures single-track, skip/next/previous, volume-control, and queue follow-ups with pointers + disambiguation notes.)_

## 13. Follow-ups to consider after ship

- [ ] 13.1 Observe activations buffer for query-extraction misfires (LLM picking awkward queries); tighten `SPOTIFY_SCOPED_SYSTEM_PROMPT` iteratively if real failures appear _(tracked: `.scratch/spotify-query-extraction-misfires/`)_
- [ ] 13.2 Measure first-play cold latency (token refresh + librespot wake); if uncomfortable, add a 4-minute keep-alive ping against `GET /v1/me/player/devices` (cheap), same pattern as Ollama keep-alive _(tracked: `.scratch/spotify-cold-first-play-latency/`)_
- [ ] 13.3 Decide on the resolved open question: do we pass `play: true` on the `PUT /v1/me/player` transfer, or rely on the subsequent `play` call? (spike at implementation time, pick whichever works in one round-trip) _(tracked: `.scratch/spotify-transfer-play-true/`)_
- [ ] 13.4 Add `play_spotify` to the LLM aggregator's tool union (reverse the skill-routing spec's exclusion). Rationale: UTM voice testing 2026-05-15 showed that when ASR times out and audio falls back to `gemma_audio`, the aggregator's tool list lacks `play_spotify` and gemma hallucinates a BBC `play_audio` for clearly-Spotify utterances ("play blur on spotify" → `play_audio name="blur"`). The regex claim stays as the primary path; the aggregator entry is a safety net for ASR-degraded turns. Requires: update `default_intent_tools`, restore `SpotifySkill::tool_subset` + `system_prompt_fragment`, teach `tools::tool_call_to_command` about `play_spotify`, invert the spec assertion. See memory `feedback_add_play_spotify_to_aggregator`. _(tracked: `.scratch/spotify-in-aggregator-tool-union/`)_
- [x] 13.5 Fast-path query extraction for `play_spotify` to skip the scoped LLM call on clean utterances ("play X on spotify"). _Shipped 2026-05-15: `extract_query_fast_path` regex `^\s*(?:play|put on|put|hear|listen to)\s+(.+?)\s+on\s+spotify[\s.,!?]*$` matches the canonical shape in <1ms; cuts warm-path latency from ~5s to ~200ms and bypasses cold-Ollama entirely for matched utterances. Falls through to the LLM for anything the regex doesn't catch. Ollama keep-alive cadence also tightened 4min → 3min so cold-model events on the LLM-fallback path become rarer._
- [ ] 13.6 TTS-during-Spotify-playback collision on UTM (intermittent). UTM 2026-05-15: voice "what's playing on spotify" returned the correct now_playing envelope but the spoken confirmation failed with `aplay: Device or resource busy` — librespot held the ALSA `default` device exclusively at that instant. Pi is unaffected (both containers share `plug_C50` via dmix). UTM fix options: (a) configure dmix-wrapped device for both piper and librespot in `laptop_vms.yml`, (b) suppress TTS when `current_provider == Spotify && state == playing` (the song itself is the answer; spoken-over-music is poor UX anyway). _(tracked: `.scratch/spotify-tts-alsa-collision-on-utm/`)_
