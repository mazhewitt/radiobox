## Context

The proposal commits to: Spotify Web API client in the orchestrator (Rust), librespot as a separate Quadlet container on Pi/UTM (no gluetun), `SpotifySkill` shaped like the other regex-claim + scoped-dispatch skills. Album/playlist MVP, music-is-the-ack, dedicated kitchen account.

That leaves a handful of decisions whose answers shape implementation more than they shape user behaviour — they are the focus of this document. Anything covered fully by the proposal (e.g. *why* librespot over Connect-to-external) is not re-litigated here.

Affected:
- `crates/radiobox-orchestrator/` — new `spotify/` module, new skill, edits to two existing skills, one new piece of shared state
- `deploy/ansible/...` — new librespot Quadlet, deploy-side bootstrap doc
- `design/DESIGN.md`, `design/ROADMAP.md` — updated after ship

## Goals / Non-Goals

**Goals:**
- Decide where `current_provider` lives, who writes it, and who reads it — without growing into a generic "providers framework."
- Decide how the orchestrator addresses the librespot device (stored ID vs lookup by name) and tolerate librespot restarts gracefully.
- Specify the OAuth bootstrap flow concretely enough that someone can build it without re-deciding the shape.
- Lock in the librespot container shape (network, ipc, ALSA, version pinning, supervision).
- Sketch the `SpotifySkill` scoped system prompt — just enough that the implementation task isn't a guessing game.
- Define the failure modes that need spoken errors vs silent fallthrough.

**Non-Goals:**
- Single tracks, skip/next/previous, volume, recommendations, queue inspection — all deferred (proposal Non-Goals).
- Multi-account or multi-room. The household has one kitchen Pi and one dedicated Spotify slot (`project_deployment_single_household`, `project_kitchen_spotify_account`).
- A general-purpose multi-provider abstraction. We have exactly two providers (BBC, Spotify); a `Provider` enum with two variants is the right shape. Don't generalise prematurely.
- Re-litigating Connect-to-external, ncspot, or spotifyd-vs-librespot — settled in proposal / pre-proposal conversation.

## Decisions

### D1. `current_provider` lives in orchestrator app state, single `Arc<RwLock<Provider>>`

```rust
pub enum Provider { Bbc, Spotify }
```

Owned by the orchestrator's `AppState` (same struct that holds the resolver client, ollama client, etc.). Initial value: `Provider::Bbc` (BBC is the historical default and most-used path).

**Who writes it:**
- `SpotifySkill::dispatch`, on successful `play_spotify` call, sets it to `Spotify`.
- Any successful BBC dispatch (live station claim, scoped BBC dispatch on success) sets it to `Bbc`.
- **Not** written by stop/pause. Stopping Spotify doesn't switch us back to BBC — it just stops Spotify. Provider remains `Spotify` until a different provider actually plays something.

**Who reads it:**
- `playback_control` (stop/pause/resume) — branches to mpv vs Spotify backend.
- `now_playing` — branches data source.
- The activations buffer records it on each turn (`current_provider` alongside `route_path`), for observability.

**Lifecycle edges (explicit):**
- *Container restart*: `Provider::Bbc` again. Acceptable — first command after a restart re-establishes provider. No persistence to disk.
- *Spotify album naturally ends*: provider stays `Spotify`. If user then says "play Radio 4" → BBC dispatch → switches. If user says "pause" right after end-of-album → Spotify pause API call is a no-op; tolerable.
- *Spotify Connect device disappears* (librespot crash, network blip): next stop/pause call gets a 404 from Spotify Web API. We don't try to recover — we log, return a spoken error, and leave the provider state alone.

**Alternatives considered:**
- *Last-dispatched-skill in the route tracker*: would conflate routing with backend state. Rejected — routing is observability, this is operational state.
- *Per-resource current* (e.g. `current_bbc_episode + current_spotify_context`): generalises too early. Two providers, one switch, done.

### D2. Device lookup by name on every play; no stored device_id

On each `play_spotify`:
1. `GET /v1/me/player/devices`
2. Pick the device whose `name == "Radiobox"`.
3. If found and `is_active=false`, transfer playback with `PUT /v1/me/player` (body: `{ device_ids: [id] }`).
4. `PUT /v1/me/player/play` with `context_uri` and `device_id`.

Cost: one extra HTTP roundtrip on every play (~80–150 ms warm). Not enough to matter against the cold-start budget of token refresh + librespot wake.

**Why not cache the device_id:**
- Spotify recycles device IDs on librespot restart. A cached ID becomes a 404 that requires the same fallback path anyway.
- Cache invalidation is a bug factory. The retry-after-404 path is identical to the lookup path, so the cache buys nothing except more code paths to test.

**Alternatives considered:**
- *Stored device_id with 404 retry*: same network cost in steady state if the ID stays stable, but doubles the cost on first failure and adds a stale-cache failure mode. Rejected for complexity.
- *Hardcode device_id in config*: requires the user to find the ID after pairing and bake it in. Bad UX.

### D3. OAuth refresh token flow

**One-time bootstrap (laptop):**
A small Rust binary `spotify-auth` (under `crates/radiobox-orchestrator/examples/` or its own bin target) drives the Spotify auth-code-with-PKCE flow:
1. Opens `https://accounts.spotify.com/authorize` in the user's browser with scopes `user-read-playback-state user-modify-playback-state user-read-currently-playing`.
2. Receives the redirect on `http://127.0.0.1:8888/callback` (loopback redirect — Spotify-supported).
3. Exchanges code → access + refresh token.
4. Persists `{ refresh_token, client_id, obtained_at, scopes }` as JSON to a target path (default: `./spotify-token.json`).
5. Prints next step: scp this file to the Pi at `/var/lib/radiobox/spotify-token.json` (or runs the scp if `--pi-host` is supplied).

`make spotify-auth` invokes this with sane defaults. Idempotent — re-running overwrites the file.

**Runtime (orchestrator):**
- `SpotifyClient::new` loads the refresh token at boot, immediately performs a refresh to get an access token. Boot continues whether or not refresh succeeded; if it failed, `SpotifyClient` enters a degraded state and `SpotifySkill::dispatch` returns a spoken error ("Sorry, Spotify isn't authorised right now").
- Access tokens last 1 hour; we refresh on 401 or when ≤5 min remain. Refresh writes the new access token to memory only — refresh token is unchanged unless Spotify rotates it (rare; when it happens, we persist the new one back to the same path).
- All token I/O is gated by an internal `tokio::sync::Mutex` to avoid concurrent refresh races.

**Secret storage:**
- Refresh token is on disk in `/var/lib/radiobox/spotify-token.json`, mode 0600, owned by the orchestrator UID.
- `RADIOBOX_SPOTIFY_CLIENT_ID` is in the Quadlet environment (not secret; client_id is public).
- No client_secret needed (PKCE flow); this is deliberately the simpler auth shape.

**Alternatives considered:**
- *Device authorization grant*: works without a browser but UX is worse (user types a code into a phone). Loopback redirect is fine — bootstrap is laptop-driven.
- *Spotify "developer mode" — embed client_secret*: rejected. PKCE avoids needing a secret at all and is the recommended flow for installed apps per Spotify docs.

### D4. librespot container shape

Quadlet unit at `deploy/ansible/.../librespot.container.j2`:

```ini
[Container]
ContainerName=radiobox-librespot
Image=docker.io/librespot-org/librespot:0.5.0   # PIN — do not track latest
PodmanArgs=--ipc=host
Environment=ALSA_DEVICE=plug_C50                # baked alias per project_pi_audio_portaudio_alias
Exec=librespot \
  --name Radiobox \
  --backend alsa \
  --device ${ALSA_DEVICE} \
  --bitrate 320 \
  --cache /var/cache/librespot \
  --disable-audio-cache \
  --enable-volume-normalisation \
  --initial-volume 60 \
  --zeroconf-port 5354
Volume=librespot-cache:/var/cache/librespot
Network=host                                    # zeroconf discovery requires LAN

[Install]
WantedBy=default.target
```

**Why `--network host`:** Spotify Connect discovery is mDNS-based. Containerised mDNS over Podman bridge is painful; `--network host` is the documented librespot deploy shape for LAN discovery. We are explicitly outside gluetun's netns, so host networking is acceptable.

**Why `--disable-audio-cache`:** the kitchen Pi has limited disk and the cache is just track audio we'd re-fetch from Spotify; not worth the wear.

**Why pin the version:** Spotify periodically tightens the Connect protocol; librespot updates lag by days/weeks. Pinning lets us upgrade deliberately. Tag is bumped manually in a separate change, tested on UTM first.

**Why `--ipc=host`:** ALSA dmix needs a shared SysV SHM segment across containers (per `project_alsa_dmix_ipc_namespace`). Without it, librespot opens its own dmix and contends with mpv / piper for the hw slave.

**Restart semantics:** standard Podman restart-on-failure. If librespot dies, it comes back, re-advertises, and the next `device lookup by name` (D2) finds it. The Spotify account's pairing persists across restarts so no re-pair needed.

**One-time pairing:** documented in `deploy/README.md` under a "First boot" section. Steps: (1) `make deploy-pi`, (2) on a phone signed into the kitchen Spotify account, open Spotify → Connect → tap "Radiobox", (3) confirm audio plays. After that, the Pi is permanently linked to the kitchen account from Spotify's perspective.

### D5. `SpotifySkill` shape and scoped prompt

`SpotifySkill::claim` returns `Some(claim)` iff the utterance matches `\bspotify\b` (case-insensitive, word-bounded). No further parsing in claim — claim just stakes ownership.

`SpotifySkill::dispatch` issues a scoped LLM call:
- Model: `gemma4:e4b` (warm, per `project_latency_observability` / `feedback_piggyback_warm_gemma`).
- Tool list: `[play_spotify]` only.
- System prompt: `SPOTIFY_SCOPED_SYSTEM_PROMPT` — describes Spotify as the user's music account, instructs the LLM to extract a clean search query, prefers album/playlist phrasing, omits cross-skill rules (per `skill-routing` spec).

Prompt sketch (final wording goes in code; this is the shape):

> You receive an utterance the user has spoken to a kitchen voice assistant. They want to play music from their Spotify account. Call `play_spotify(query)` with a short search query that captures the artist, album, playlist, or genre they want — strip filler words ("please", "for me", "would you"), and strip "on Spotify" / "spotify" since the search runs against Spotify by definition. If the request mentions a specific album or playlist by name, use that. If it's a genre or mood ("some dance", "something upbeat"), pass that through as the query. Never call `play_spotify` without a `query`. Do not respond with prose — call the tool.

The proposal already says "no canned-confirm WAV" — the tool handler returns `Ok(())` and the system stays quiet; audio is the ack.

### D6. Provider-aware `playback_control` and `now_playing`

Both currently dispatch directly to the resolver (BBC, mpv-backed). Change:

```rust
match *state.current_provider.read().await {
    Provider::Bbc => /* existing path */,
    Provider::Spotify => /* spotify client call */,
}
```

`SpotifyClient` gains:
- `pause(&self) -> Result<()>` → `PUT /v1/me/player/pause` on the named device
- `resume(&self) -> Result<()>` → `PUT /v1/me/player/play` with no body (resume)
- `currently_playing(&self) -> Result<Option<NowPlaying>>` → `GET /v1/me/player/currently-playing`

No `stop` per se — Spotify's pause is the closest to "stop" semantics, and the next `play_spotify` will replace the context. Aligning "stop" → pause is the right move; BBC's mpv-stop is more destructive but Spotify users wouldn't notice the difference.

### D7. Failure modes — spoken vs silent

| Failure | Response |
|---|---|
| OAuth refresh fails at boot | Silent at boot; spoken "Spotify isn't authorised right now" on first invocation. |
| Search returns zero results | Spoken: "I couldn't find anything for <query>." |
| Device not found (librespot down) | Spoken: "The kitchen speaker isn't online for Spotify." |
| Web API 5xx | Spoken: generic "Sorry, Spotify isn't reachable right now." |
| LLM doesn't emit `play_spotify` (refusal, prose) | Silent (consistent with `project_voice_audio_refusal`). |
| User says "play X on spotify" with no extractable query (`\bspotify\b` alone) | Spoken: "What would you like to play?" — but only if the LLM emits a tool call with an empty/whitespace query. If it just doesn't tool-call at all, silent. |

## Risks / Trade-offs

- **OAuth refresh token rotation**: Spotify *can* rotate refresh tokens (rare in practice; well-documented behaviour). If we miss the rotation, we lose access. Mitigation: refresh handler always inspects the response for a new `refresh_token` field and writes it back to disk if present. Risk that two orchestrator instances race on refresh is moot — single Pi, one instance.
- **librespot version upgrade breaks the contract**: Spotify protocol changes can land in a new librespot release that we then pull and break. Mitigation: version pin in Quadlet, manual upgrades, tested on UTM first.
- **Stream-quota / concurrent-device errors**: a household member could be playing Spotify on the same kitchen account elsewhere. Spotify's behaviour: the new device takes over, the other stops. UX-wise that's fine for a single-household kitchen install — but worth knowing the API doesn't fail in that case, it just yanks. No mitigation needed.
- **`current_provider` desync**: if BBC plays audio without going through the BBC skill's success path (manual mpv invocation in a test, e.g.), the flag stays on `Spotify` and pause routes wrong. Mitigation: only production paths flip the flag; tests that touch playback assert provider state explicitly.
- **First-play cold latency** (proposal risk, restated for completeness): ~2–4 s from cold. If this proves annoying in real use, add a 4-minute keep-alive ping that calls `/v1/me/player/devices` (cheap) — same pattern as `project_ollama_openai_compat_keep_alive`.
- **Query-extraction misfires**: LLM produces awkward queries that Spotify ranks poorly. Mitigation: observe via activations buffer; tighten prompt iteratively post-ship. The MVP scope (album/playlist only) materially reduces the disambiguation surface compared to single-track search.

## Migration Plan

Single deploy, additive:

1. **Spotify app registration** (manual, one-time): register a Spotify developer app under the kitchen account; record `client_id`. Add `http://127.0.0.1:8888/callback` as a redirect URI.
2. **Implementation lands** behind no flag — `SpotifySkill` is registered unconditionally. If OAuth is not configured, it returns the "not authorised" spoken error.
3. **OAuth bootstrap**: `make spotify-auth` on laptop, scp token to Pi at `/var/lib/radiobox/spotify-token.json`.
4. **Deploy to UTM** first via `make deploy-utm` for smoke (does librespot come up, does device lookup work, does a real play succeed). Audio confirmable via Lima's `audio: coreaudio` (`project_dev_vm_lima_audio`).
5. **Deploy to Pi** via `make deploy-pi`. One-time phone pairing (D4).
6. **First-week observation**: review activations buffer for `current_provider == Spotify` turns; spot-check query extraction quality.

**Rollback:** `SpotifySkill` registration is a single line; commenting it out reverts routing. The librespot container can stay running idle (it consumes negligible resources when not playing). Rollback does not require touching deploy.

## Open Questions

- **Device-not-active behaviour on transfer**: when we `PUT /v1/me/player` to transfer to librespot, do we set `play: true`? Letting the subsequent `play` call handle it is cleaner, but Spotify docs are ambiguous on whether transfer-without-play leaves the device "selected but silent" reliably. Spike this at implementation time; pick whichever empirically works in one round-trip.
- **Query extraction on multi-clause utterances**: "play some jazz on spotify and turn it up" — we extract "jazz" but the user also asked for volume. MVP: ignore the volume clause (volume is not in scope). Worth surfacing in the prompt so the LLM doesn't try to invent a volume tool.
- **Pause across a phone session**: if the user is also playing Spotify on their phone (different account, separate stream), "pause" hits the kitchen account only — fine. But if they ever pair the kitchen Pi to their personal account by mistake during pairing, the wrong device gets paused. Pairing-step doc should call out: "make sure the phone is signed into the kitchen account before tapping Radiobox."
- **Should `now_playing` for Spotify include album art metadata?** Currently `now_playing` is text-only (TTS). Album art has no consumer. Probably leave it out; revisit if a UI ever materialises.
