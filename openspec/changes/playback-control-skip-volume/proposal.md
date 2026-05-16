## Why

Two S4 (Spotify) playback follow-ups were deferred at ship time and tracked in [`.scratch/spotify-deferred-followups/README.md`](../../../.scratch/spotify-deferred-followups/README.md): voice-driven track skip (`next`/`previous`) and voice-driven volume control (`up`/`down`). Both extend the same `playback_control` surface and share the same provider-branching shape already used for `pause`/`resume`/`stop`. Grouping them is cheaper than two separate changes because they touch the same skill module, the same MCP envelope, and the same routing-by-`current_provider` decision the orchestrator already makes.

Phase 3 (on-VM containers) is otherwise stable; this is a Phase 3 capability expansion, no infrastructure work.

## What Changes

- Extend the `playback_control` MCP tool's `action` enum from `pause | resume | stop` to `pause | resume | stop | next | previous | restart | volume_up | volume_down`.
- Add orchestrator skill claims (regex) for: `next`, `skip`, `previous`, `previous track`, `go back`, `restart the track`, `rewind to the beginning`, `start over`, `play again`, `turn it up`, `turn it down`, `louder`, `quieter`, `volume up`, `volume down`.
- Route `next`/`previous` by `current_provider`:
  - **Spotify** → `POST /v1/me/player/next` / `POST /v1/me/player/previous`.
  - **BBC** → graceful refusal envelope, spoken confirmation: "there's nothing to skip on the radio".
- Route `restart` (works for both providers):
  - **Spotify** → `PUT /v1/me/player/seek?position_ms=0` on the active track.
  - **BBC on-demand** (podcast/episode) → resolver `POST /seek` to seek mpv to position 0.
  - **BBC live radio** → graceful refusal, spoken: "can't restart live radio".
- Route volume per the design decision (provider-aware vs host-side ALSA — see [design.md](design.md) D1).
- Update the activations-buffer/route_path observability to record the new actions alongside existing ones (no schema break — same field, new values).

This is **NOT** a BREAKING change to the MCP surface: existing `pause`/`resume`/`stop` callers are unaffected; new actions extend the enum.

## Capabilities

### New Capabilities

None. Both features are extensions of existing capabilities; no new spec file needed.

### Modified Capabilities

- `playback`: `playback_control` routing requirement gains `next`/`previous` actions branched on `current_provider`; new requirement covers volume routing.
- `spotify-playback`: adds requirements for Spotify-side `next`/`previous` and (if provider-aware volume) Spotify Connect volume.
- `mcp-tool-surface`: extends the `playback_control` action enum and adds the `set_volume` tool to the tool inventory.
- `skill-routing`: adds regex-claimed skills for skip/previous/volume utterances.

## Impact

**Code**

- [crates/radiobox-orchestrator/src/skills/playback_control.rs](../../../crates/radiobox-orchestrator/src/skills/playback_control.rs) — extend `action` enum, add provider branches for skip.
- [crates/radiobox-orchestrator/src/spotify/mod.rs](../../../crates/radiobox-orchestrator/src/spotify/mod.rs) — add `next()`, `previous()`, and (if provider-aware) `set_volume()` methods on `SpotifyClient`.
- Orchestrator MCP tool registry — register `set_volume`, update `playback_control` schema.
- Orchestrator skill router — new regex claims for skip/volume phrases.
- [openspec/specs/playback/spec.md](../../specs/playback/spec.md), [openspec/specs/spotify-playback/spec.md](../../specs/spotify-playback/spec.md), [openspec/specs/mcp-tool-surface/spec.md](../../specs/mcp-tool-surface/spec.md), [openspec/specs/skill-routing/spec.md](../../specs/skill-routing/spec.md) — delta specs.

**APIs**

- New Spotify Web API endpoints called: `POST /v1/me/player/next`, `POST /v1/me/player/previous`, `PUT /v1/me/player/seek?position_ms=0`, and `PUT /v1/me/player/volume`.
- Resolver: gains two new endpoints — `POST /volume/host` (host ALSA mixer ±delta) for BBC volume, and `POST /seek` (mpv seek to absolute position) for BBC on-demand restart. No changes for skip.

**Tests**

- Unit tests for new playback_control action branches (per provider).
- Skill-router regex unit tests for new utterances.
- Integration test: Spotify session running → "skip" → Spotify `next` API called; BBC live radio → "skip" → graceful error envelope.

**Out of scope**

- Single-track playback (the third S4 deferred item in [`.scratch/spotify-deferred-followups/README.md`](../../../.scratch/spotify-deferred-followups/README.md)) — it's a search/resolve concern, not playback control. Tracked separately.
- Cross-provider queue / "play next as queue" — explicitly listed as not happening in the scratch issue.
- Absolute volume "set to 40%" — only included if D1 picks provider-aware and the family asks for it. Default ship surface is up/down only.
