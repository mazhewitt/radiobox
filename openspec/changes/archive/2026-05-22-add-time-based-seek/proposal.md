## Why

Users want fine-grained "rewind/forward N minutes" control during voice playback — e.g. "Hey Jarvis, rewind 5 minutes", "skip forward 30 seconds", "go back an hour". Today the orchestrator only exposes `restart` (jump to programme/episode start) and `back_to_live` (jump to live edge); there's no incremental seek. This closes the most-requested family-usability gap that sits between those two endpoints.

This sits in Phase 3 (on-VM containers, all providers live) and reuses the existing `POST /seek` machinery the resolver already exposes for restart/back-to-live.

## What Changes

- New voice action: `SeekRelative { delta_s: i32 }` (negative = rewind, positive = forward) joining `Restart`/`BackToLive` in `playback_control`.
- Regex fast path covers the bounded grammar ("rewind/go back/skip back N seconds/minutes/hours", "forward/fast forward/skip ahead N …"). LLM aggregator path covers number words and looser phrasings.
- Bare verbs ("rewind", "forward") with no quantity → graceful refusal asking for an amount.
- New resolver `/seek` mode: `{ delta_s: ±N, mode: "relative_on_demand" }` so the resolver does the arithmetic and clamping in one round trip.
- BBC live `/seek` gains a forward-while-rewound path: on the shim URL, positive delta is an mpv IPC `seek +N relative`. If it would land at/past the live edge, the resolver swaps shim→master automatically (existing live_edge machinery) and the spoken confirmation is "back at live".
- Spotify gets the same `seek_relative` action: orchestrator reads current position, clamps, and issues `PUT /v1/me/player/seek`.
- Spoken confirmations cover the latency: "rewound 5 minutes" / "forward 5 minutes"; edge phrasings: "at the end of <title>" (past duration), "already at the end" (forward at live edge), out-of-buffer reuses the existing "can't rewind that far on live radio".

Tiers/targets: Tier 2/3 (BBC API + browser-resolved on-demand), Tier 0 (Spotify Web API). Deployment targets unchanged — orchestrator on the Pi/UTM stack, resolver on the VM.

## Capabilities

### New Capabilities
(none — this extends existing playback surfaces)

### Modified Capabilities
- `playback`: adds the `seek_relative` action to `playback_control`, the per-provider routing matrix for rewind/forward, the new resolver `/seek` `relative_on_demand` mode, and the forward-while-rewound semantics for live HLS.
- `skill-routing`: registers regex patterns for the `seek_relative` grammar in `PlaybackControlSkill`, and adds the bare-verb refusal scenario.

## Impact

- **Rust orchestrator** (`crates/radiobox-orchestrator`):
  - `skills/playback_control/mod.rs`: new `PlaybackAction::SeekRelative { delta_s }`, new regex patterns, dispatch arm.
  - `skills/playback_control/seek.rs` (new): voice adapter mirroring `restart.rs`/`back_to_live.rs`.
  - `playback_ops/seek.rs` (new): provider-aware routing (BBC on-demand, BBC live edge/shim, Spotify), single owner per existing pattern.
  - `http/playback.rs`: MCP envelope wiring for `playback_control` action `seek_relative`.
  - `spotify/playback.rs`: read currently-playing position → clamp → seek call.
  - `radiobox-common::tool_schemas`: `PlaybackControlRequestAction` gains a `SeekRelative` variant; MCP tool schema updated.
  - `radiobox-voice`: `PlaybackAction` enum updated; duration-parsing helper (reuse from `voice-timers`/`maths-and-conversions` if available, otherwise add a small shared parser).
- **Node resolver** (`resolver/`): `POST /seek` accepts `mode: "relative_on_demand"` and `mode: "relative_within_buffer"` (forward-while-rewound); existing `relative_back_from_live` extended to handle the live-edge auto-swap on positive deltas.
- **Picker corpus**: `picker_aug.csv` gains real family phrasings for rewind/forward (per [[feedback_picker_corpus_actual_family_phrasings]] — populated from observed utterances, not synthetic synonyms).
- **No CLAUDE.md or DESIGN.md changes required.**
- **No new dependencies.**
