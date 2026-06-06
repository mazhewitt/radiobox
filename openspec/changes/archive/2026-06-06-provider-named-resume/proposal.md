## Why

Today only the bare verb `resume` is understood, and it routes to whichever provider is currently active. A user who says "resume the BBC" while Spotify was last playing gets the wrong thing — the phrase even falls through to `SpotifySkill` (it matches `\bspotify\b`) and tries to *play* rather than resume. Households switch between BBC and Spotify constantly; naming the source you want back ("resume the BBC", "resume Spotify") is a natural ask that currently fails.

This is Phase 2 work (orchestrator skill routing + playback control). It touches the Mac Studio orchestrator only — no satellite or VM changes. BBC paths use the resolver (Tier 1–3); Spotify uses the in-process Web API client.

## What Changes

- Add provider-named resume commands: "resume the bbc" / "resume bbc" / "resume the radio" / "resume radio" → BBC; "resume spotify" → Spotify. Claimed by `playback-control` ahead of `bbc`/`spotify` so they are deterministic and never mis-route to `play_spotify`.
- Introduce **per-provider playback memory** (`last_bbc`, `last_spotify`) recorded on every successful play, holding enough to resume: content kind, title/station, and a position cursor. This is the resume target and the basis for the "nothing playing" decision.
- Resume semantics: if the named provider's session is still warm (paused/playing), unpause in place (position kept); if cold/dead, re-resolve from per-provider memory and **seek to the stored cursor**; if that provider never played this session, speak a provider-specific "there's nothing playing on the BBC/Spotify right now".
- A provider-named resume **switches `current_provider`** to the named provider (the outgoing provider is already paused by the wake/listen duck; the text/MCP path pauses it defensively).
- **Title- and time-aware spoken confirmation**: live radio with a cursor → "Resuming BBC Radio 4 from four forty-four pm"; on-demand/podcast → "Resuming The Food Programme"; live radio without a cursor → "Resuming Radio 4".
- **BREAKING (spec-level)**: the `playback` rule "`current_provider` SHALL NOT be written by `playback_control`" is relaxed — a resume that *names* a provider may switch it. Bare `resume` is unchanged.

## Capabilities

### New Capabilities
- `provider-named-resume`: recognising "resume <provider>" commands, resolving the resume target from per-provider memory, the warm-unpause vs cold-replay-with-seek behaviour, provider switching on resume, the title/time-aware spoken confirmation, and the "nothing playing" errors.

### Modified Capabilities
- `playback`: the `current_provider` write rule is amended so a provider-named resume switches the active provider; bare `playback_control` resume/pause/stop behaviour is otherwise unchanged.

## Impact

- Code: `crates/radiobox-orchestrator/src/skills/playback_control/` (new regex patterns + `ResumeProvider` action + dispatch), `server.rs` (`last_bbc`/`last_spotify` state), `skills/bbc.rs` + `skills/spotify.rs` (record per-provider memory on play), `http/playback.rs` (MCP parity + defensive pause), confirmation/TTS for the time-aware phrase, `resolve` for live behind-live offset → broadcast clock-time.
- APIs: no new external APIs; reuses resolver `/state`, `/play`, `/seek`, `/unpause` and the Spotify Web API resume/play/seek already in use.
- Specs: new `provider-named-resume`, modified `playback`. Routing precedence interacts with `skill-routing` and `spotify-playback` but no requirement changes there.
