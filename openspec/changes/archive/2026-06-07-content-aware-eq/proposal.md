## Why

The kitchen speaker (AudioPro A10 MkII) has a fixed EQ. Tuned for music ("Dance"),
spoken stations like Radio 4 and podcasts sound muffled; tuned for speech ("Spoken
Word"), music sounds thin. The household was switching the preset by hand on the
speaker, which is annoying and rarely done. Since the system already knows what it
is playing — a music station vs a talk station, a Spotify track vs a podcast — it
can pick the right EQ automatically.

This is Phase 2 work (orchestrator only). It touches the Mac Studio/Pi orchestrator,
talks to the speaker over the **local LAN** (no VPN, no content tiers involved), and
is a pure side effect of the existing play paths — it changes no playback contract.

This change documents behaviour that has already shipped (the spec was written
retroactively to capture the implemented capability).

## What Changes

- On every successful play, the orchestrator classifies the content as **music** or
  **speech** and switches the speaker's EQ to the matching preset (default `Dance` /
  `Spoken Word`).
- Classification is by source: BBC live music stations and Spotify
  tracks/albums/playlists/artists are music; BBC talk stations, all BBC on-demand
  programmes, and Spotify podcasts (shows/episodes) are speech. Unknown live stations
  default to speech.
- The switch is **deduplicated** — it is sent only when the music/speech profile
  changes, not on every play.
- It is **best-effort**: an unreachable or slow speaker logs a warning and never
  blocks, delays, or fails playback. A failed attempt is not remembered, so the next
  play retries.
- EQ is controlled over the speaker's LinkPlay HTTP API (`EQOn` then
  `EQLoad:<preset>`), preferring HTTPS (self-signed cert accepted) with HTTP fallback.
- The feature is **off by default** and enabled per host via env/inventory; presets
  are configurable to match the names the speaker actually exposes.

## Capabilities

### New Capabilities

- `content-aware-eq`: classifying the now-playing content as music or speech, mapping
  that to a configured speaker EQ preset, switching the speaker only on a profile
  change, doing so best-effort without affecting playback, and the local-LAN HTTP
  transport and configuration surface.

### Modified Capabilities

- None. EQ switching is a side effect of the existing play paths and changes no
  playback, resolver, or routing contract.

## Impact

- **Targets:** mac-studio / Pi orchestrator only. No satellite, VM, or resolver
  changes. No content tiers or VPN involved (LAN-local speaker control).
- **Code:** `crates/radiobox-orchestrator/src/eq.rs` (new), wired into the BBC,
  on-demand, and Spotify play paths; `eq_config` + `last_eq_profile` on
  `ServerState`. New dependency `percent-encoding`.
- **Config:** `RADIOBOX_A10_EQ_{ENABLED,HOST,MUSIC_PRESET,VOICE_PRESET,TIMEOUT_MS}`
  rendered in `orchestrator.env.j2`; enabled on the Pi in `group_vars/pi.yml`.
  Env-only change — takes effect on `systemctl restart radiobox-orchestrator`.
