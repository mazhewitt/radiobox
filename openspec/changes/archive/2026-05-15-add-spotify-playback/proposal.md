## Why

S4 in the roadmap proposes Spotify as the second content provider — proof that adding a domain is additive, not a refactor. The slice has sat optional/idle since BBC stabilised; it's now an obvious next step because:

- The picker / scoped-dispatch / aggregator-safety-net pattern (S3.5–S3.7) is the canonical shape for a new content-provider skill. Spotify slots in additively.
- The household has a dedicated Spotify Premium slot for the kitchen Pi (see `project_kitchen_spotify_account`). Premium unblocks the librespot Connect receiver path; the dedicated account means voice playback on the Pi doesn't fight with the user's personal phone for Spotify's one-active-stream-per-account constraint.
- Spotify is not geo-gated. The gluetun / netns isolation that BBC needs is dead weight here — Spotify's container shape is materially simpler than BBC's.
- Routing is already half-built: `\bspotify\b` regex-claiming has been the agreed routing rule since `project_spotify_disambiguation`. This change is the first to actually ship the consumer.

The roadmap entry leaves one design decision open: Spotify Connect to an external device, or librespot on the Pi. Because the Pi *is* the speaker (single-household kitchen install, no roaming, no second site — see `project_deployment_single_household`), librespot is the only path that produces audio. Connect-to-external would require a device that doesn't exist in the install.

This proposal also makes a structural call: the Spotify Web API client lives **in the orchestrator**, not in a new resolver service. The existing `resolver/` is shaped around browser automation + UK-gated HLS; Spotify needs neither. Forcing Spotify through that shape because of the "resolver = content access" principle would be cargo-culting the abstraction. One small Rust module in the orchestrator + one new librespot container is leaner than a second Node service.

## What Changes

- New `SpotifySkill` in the orchestrator. Regex-claims `\bspotify\b` (consistent with `project_spotify_disambiguation`), then dispatches a scoped LLM call with one tool (`play_spotify`). The LLM's job is to extract a clean search query from the utterance ("please put on some jazz on spotify thanks" → `query="jazz"`).
- New `SpotifyClient` module in the orchestrator (Rust, reqwest-based):
  - Stored OAuth refresh token for the dedicated kitchen account; refresh on 401.
  - Search `/v1/search?type=album,playlist`; rank by Spotify popularity, tiebreak to playlist (more music-hours per play).
  - Play via `PUT /v1/me/player/play` with `context_uri` (the album/playlist URI) and `device_id` (the librespot instance, looked up by `device_name="Radiobox"` on each play to avoid storing a brittle device_id).
- New `librespot` container shipped via Quadlet. Headless, advertises as Spotify Connect device `Radiobox`. Runs with `--ipc=host` for ALSA dmix (per `project_alsa_dmix_ipc_namespace`). Outside gluetun's netns. Audio out is a fourth sink alongside the existing three (`project_pi_audio_three_sinks`); the device knob is a baked ALSA alias, same pattern as `project_pi_audio_portaudio_alias`.
- One-time pairing: a deploy-side bootstrap step (not code). First time librespot comes up, the kitchen Spotify account on a phone must "see" Radiobox and tap it once. After that, the device is discoverable to the same account indefinitely; we look it up by name on each play, so no device_id is stored.
- Provider-state plumbing on `playback_control` and `now_playing`. Today both are BBC-only. They gain a `current_provider: Provider` switch (enum `Bbc | Spotify`) set when the most recent successful dispatch was Spotify, cleared back to BBC when a BBC dispatch succeeds. Stop / pause / resume route to the right backend; `now_playing` reads the right source.
- The music itself is the ack. No new canned-confirm WAV. When `play_spotify` succeeds, audio starts within a couple of seconds and that's the user-visible signal. (Failure paths still need spoken error responses through the existing channel.)
- New OAuth bootstrap script: a one-time `make spotify-auth` (or similar) that drives the auth-code flow on the laptop, persists the refresh token to the orchestrator's config dir on the Pi, prints next steps.
- Roadmap update: S4 marked DONE with the chosen shape (librespot in own container, Web API client in orchestrator, album/playlist MVP).

**Explicitly NOT in this slice:**
- Single tracks. Album/playlist only. The 3-minute-then-silence UX is wrong for a kitchen speaker; album/playlist also sidesteps the worst track-name disambiguation pain ("Imagine" track vs artist).
- Skip / next / previous. Stop routes through `playback_control` (must work); everything else is deferred.
- Volume control.
- Recommendations ("play something I like").
- Multi-room / multi-device.
- Spotify as the default boot provider.

## Capabilities

### New Capabilities

- `spotify-playback` — voice-initiated playback of Spotify albums and playlists on the kitchen Pi via a household-account Connect receiver. Scope: album/playlist search + start playback; stop/pause via shared `playback`. Does not yet cover single tracks, skip, queue inspection, or recommendations.

### Modified Capabilities

- `playback` — gains a provider switch. Today's spec assumes BBC; this change adds requirements for tracking the current provider and routing stop / pause / resume to either the BBC backend (mpv) or the Spotify backend (Web API). Adds a requirement that `now_playing` reads from the current provider.
- `skill-routing` — adds Spotify to the regex-claiming skill set. No picker change (Spotify is regex-claimed end-to-end, never advertised in the picker prompt; consistent with the live-BBC-station fast path).
- `mcp-tool-surface` — adds `play_spotify(query: string)` to the tool surface. Tool is scoped-dispatch only; not in the aggregator's union (Spotify never reaches the aggregator — it's always claim-routed).

## Impact

- **Code:**
  - `crates/radiobox-orchestrator/src/skills/spotify.rs` (new) — `SpotifySkill` with `claim` (regex `\bspotify\b`), `dispatch` (scoped LLM call), `description`, `SPOTIFY_SCOPED_SYSTEM_PROMPT`. Tool handler calls `SpotifyClient::search_and_play`.
  - `crates/radiobox-orchestrator/src/spotify/mod.rs` (new) — `SpotifyClient`: token refresh, search, play, device lookup. Async, reqwest-based.
  - `crates/radiobox-orchestrator/src/skills/playback_control.rs` — branch on `current_provider`. Stop / pause / resume routes to `SpotifyClient::pause` or existing mpv-control path.
  - `crates/radiobox-orchestrator/src/skills/now_playing.rs` — branch on `current_provider`. Reads from `SpotifyClient::currently_playing` or existing BBC source.
  - `crates/radiobox-orchestrator/src/server.rs` — register `SpotifySkill` in the regex-claim set.
  - Orchestrator state — add `current_provider: Arc<RwLock<Provider>>` (or similar; placement TBD in design.md).
  - Per-skill unit tests: `play_spotify` tool list contains exactly `play_spotify`; scoped prompt contains no cross-skill rules; query-extraction tests on representative utterances.
  - Integration test (gated, `RADIOBOX_RUN_SPOTIFY_INTEGRATION=1`): real auth refresh, real search, real play to a test device. Defaults off in CI.
- **Container / deploy:**
  - New `deploy/ansible/.../librespot.container.j2` Quadlet unit. `--ipc=host`, ALSA device override via env, network outside gluetun.
  - librespot image pinned to a specific version (not `latest`) — Spotify periodically tightens the Connect protocol; pinning lets us upgrade deliberately.
  - One-time pairing documented in `deploy/README.md` (or equivalent): boot librespot, open phone Spotify on the kitchen account, tap Radiobox, confirm audio.
  - New `make spotify-auth` Makefile target: drives the OAuth auth-code flow on the laptop, posts the refresh token to the Pi's orchestrator config (or scp's it into place). One-time, idempotent.
- **Config / secrets:**
  - New env vars: `RADIOBOX_SPOTIFY_CLIENT_ID`, `RADIOBOX_SPOTIFY_CLIENT_SECRET` (Spotify app credentials), `RADIOBOX_SPOTIFY_REFRESH_TOKEN_PATH` (orchestrator-readable path to the refresh token on disk).
  - librespot container: name = `Radiobox`, bitrate / cache configured via env in the Quadlet unit.
- **APIs:**
  - `play_spotify(query: string)` — new tool exposed in scoped-dispatch only.
  - `route_path` / `picker_pick` in the activations buffer gains the `spotify` skill id; structural addition, not breaking.
- **Specs:**
  - `spotify-playback` (NEW)
  - `playback` (MODIFY — provider switch)
  - `skill-routing` (MODIFY — Spotify in regex-claim set, NOT in picker prompt)
  - `mcp-tool-surface` (MODIFY — new tool)
- **Design docs:** `design/DESIGN.md` Skills section gains Spotify; `design/ROADMAP.md` S4 entry marked DONE with the chosen shape; brief sequence diagram in design.md showing orchestrator → Web API + orchestrator → librespot (Connect API) → ALSA.
- **Deployment:** one new container (librespot) on Pi + UTM. UTM mirror runs the same container with the same Quadlet, validating the deploy shape on every UTM cycle.
- **Phase:** Phase 3 (containers). Additive to the existing stack; no migration.
- **Risk:**
  - **OAuth refresh failures** are silent until the next play attempt. A token-refresh probe on orchestrator boot would surface staleness before voice use.
  - **First-play cold latency**: token refresh + librespot wake. Probably 2–4 s before audio. Measurable; if uncomfortable in practice, add a keep-alive ping (same pattern as `project_ollama_openai_compat_keep_alive`).
  - **librespot version drift**: Spotify occasionally tightens the Connect protocol. Pinning mitigates surprise breakage but requires opt-in upgrades.
  - **Provider-state tentacles**: `current_provider` is one piece of state, but who clears it on natural end-of-album, on BBC playback resuming, on container restart — these edges are easy to under-design. Design.md will spell them out.
  - **Query extraction quality**: the LLM may produce an over-eager query ("the beatles abbey road album" → query that Spotify search ranks oddly). Mitigation: ship and observe via activations buffer; tighten prompt if real misfires surface.
- **Sizing (rough):** ~2–3 days.
  - ~0.5 day librespot Quadlet + UTM smoke
  - ~1 day SpotifyClient (auth, search, play, device lookup, pause)
  - ~0.5 day SpotifySkill + tool + tests
  - ~0.5 day provider-state plumbing on playback_control / now_playing
  - ~0.5 day OAuth bootstrap script + one-time pairing docs
  - Iteration on real utterances (activations corpus) happens after ship.
