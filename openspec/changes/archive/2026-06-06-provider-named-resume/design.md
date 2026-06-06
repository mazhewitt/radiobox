## Context

The orchestrator holds a single `current_provider` (`Bbc | Spotify`) and a single global `last_playback` (`NowPlayingState`). Provider switching is implicit: a successful BBC or Spotify play flips `current_provider` and starts its backend, but does NOT stop the other provider. The wake/listen flow pauses the active provider at `/listening/start` (`ListenDucked`), and `note_provider_playing` cancels the owed implicit-unpause when a new play/resume happens during the window. The net effect: the outgoing provider is left *paused, holding its position* whenever you switch.

Bare `resume` is the only resume the regex layer claims today ([`^resume$`](../../../crates/radiobox-orchestrator/src/skills/playback_control/mod.rs)); it routes by `current_provider`. The BBC branch of `execute_playback_control(Resume)` currently *re-resolves and replays* `last_playback.title` rather than unpausing — a quirk we will supersede for the named-resume path. "resume spotify" / "resume the bbc" don't match `^resume$`, fall through to the aggregator, and "resume spotify" is wrongly claimed by `SpotifySkill` (`\bspotify\b`) → `play_spotify`.

This change is orchestrator-only (Mac Studio brain). No satellite, VM, or resolver-contract changes beyond reading existing endpoints.

## Goals / Non-Goals

**Goals:**
- Deterministic recognition of "resume <provider>" ahead of `bbc`/`spotify`.
- Resume the *named* provider, switching `current_provider` to it.
- Keep position when the session is warm; restore the stored cursor when re-resolving a dead session.
- Provider-specific "nothing playing" errors when that provider never played this session.
- Title- and time-aware spoken confirmation, including broadcast clock-time for live radio.

**Non-Goals:**
- Changing bare `resume` / `pause` / `stop` behaviour.
- Persisting per-provider memory across container restarts.
- Cross-provider "play the BBC" style commands (this is *resume*, not *play*).
- New phrasings beyond the core set ("the music", "put back on" were considered and dropped).

## Decisions

### D1 — Per-provider memory as the resume target (vs reusing `last_playback`)
Add `last_bbc: Option<LastBbc>` and `last_spotify: Option<LastSpotify>` to `ServerState`, recorded on each provider's play success.
- `LastBbc { kind: Live | OnDemand, station_or_title: String, cursor: Option<Cursor> }`
- `LastSpotify { uri: String, kind: SpotifyKind, name: String, position_ms: Option<u64> }`

The single global `last_playback` can't answer "what did BBC have when Spotify is active", which the "switch & replay" semantics require. Per-provider fields are the minimal addition. `None` ⇒ never played ⇒ the "nothing playing" branch — no resolver round-trip needed to decide the error.

### D2 — Warm-unpause first, cold-replay-with-seek fallback
Resume dispatch for `P`:
1. **Warm probe.** BBC: GET resolver `/state`; if `paused`/`playing`, call `resolve::unpause` (position preserved). Spotify: call `spotify.resume()`; success ⇒ done (position preserved).
2. **Cold replay.** If the probe shows the session is gone (`/state == idle`; Spotify `NoActiveSession`) and `last_P` is set: BBC `resolve::play(last_bbc)` then `/seek` to the cursor; Spotify `play_context(last_spotify)` then seek to `position_ms`. Live BBC with no cursor rejoins live.
3. **Nothing.** `last_P == None` ⇒ spoken error, no playback.

Rationale: warm-unpause is the common case (switching leaves the other provider paused), and it's both cheaper and higher-fidelity than always re-resolving. The cold path only runs when the backend session has actually died.

### D3 — `ResumeProvider(Provider)` action + anchored regex, ordered before bbc/spotify
Add a `PlaybackAction::ResumeProvider(Provider)` variant and patterns `^resume (?:the )?bbc$`, `^resume (?:the )?radio$`, `^resume spotify$` to `PLAYBACK_PATTERNS`. `PlaybackControlSkill`'s manifest already declares `before: &["bbc","spotify"]` and `aggregator_order: Some(1)`, so anchored claims here pre-empt `SpotifySkill`'s `\bspotify\b`. Bare `^resume$` stays as `Resume`.

### D4 — Provider switch + duck interaction
On success, write `current_provider = P` and call `listen_window.note_provider_playing(P)` (overrides `ListenDucked` so the owed implicit-unpause of the *other* provider is cancelled). This is the same pattern BBC/Spotify play already use, so the outgoing provider stays paused with no explicit stop.

**Implementation refinement (apply):** the defensive pause of the outgoing provider lives in the shared `playback_ops::resume_provider` core, not just the MCP adapter. The `/say` text path also goes through the regex-claim skill but has *no* `/listening/start` duck, so it needs the same defensive pause as MCP. Putting it in the core covers voice, text, and MCP uniformly; on the voice path (already ducked) it is a harmless no-op. The pause runs only once we've confirmed the named provider is resumable (`last_P` is `Some`) — so "resume the BBC" when BBC never played does NOT stop the currently-playing Spotify.

### D5 — Broadcast clock-time for the live confirmation
The "from four forty-four pm" phrase needs the broadcast wall-clock time of the resumed cursor. Source: the same live machinery `restart`/`back_to_live` already use — `schedule_cache` + the resolver's behind-live offset (`RestartOutcome::BbcLiveOk { rewound_s, programme_title }` proves this data is reachable). Compute `broadcast_time = now − behind_live_seconds`, then render to spoken words reusing the timer/weather number-to-words helpers. If the offset is unavailable we degrade to the no-cursor phrase ("Resuming Radio 4") rather than guessing.

### D6 — Confirmation selection
Decision table after a successful resume:
- live + cursor → "Resuming {station} from {spoken clock-time}"
- on-demand/podcast → "Resuming {title}"
- live + no cursor → "Resuming {station}"
Spoken via the existing `dispatch_confirmation` Piper path (live synthesis — these phrases are dynamic, not canned).

## Risks / Trade-offs

- **Live cursor → broadcast-time accuracy** → If the user had time-shifted (rewound) before pausing, `now − behind_live` still reflects the true audio position because the offset is read live from the resolver, not assumed from pause wall-time. If the resolver can't supply an offset, degrade to the station-only phrase (D5).
- **mpv liveness after a long Spotify excursion** → A paused live HLS stream may die while Spotify plays for a long time. The warm probe (`/state == idle`) catches this and falls to cold replay; live with no cursor rejoins live — acceptable.
- **Spotify Connect session retention** → `spotify.resume()` usually succeeds across a switch (Connect keeps queue/position). `NoActiveSession` is the explicit signal to replay-context; without a stored `position_ms` the episode/track restarts — acceptable fallback.
- **Regex over-reach** → All new patterns are fully anchored (`^…$`) and ordered before content skills; existing anchoring tests guard against claiming "play the bbc" etc.
- **Dynamic TTS latency** → Time-aware phrase is Piper-synthesised, not canned, so it's slower than a canned ack. Acceptable for a relatively rare command.

## Open Questions

- Does the resolver `/state` (or `/seek` precheck) already return a behind-live offset usable for D5, or does it need a small additive field? Confirm during task 1 before wiring the confirmation; if absent, ship with station-only phrasing and follow up.
