# Check whether linear 0-10 → 0-100 volume mapping feels right on the kitchen rig

Status: needs-info
Reported: 2026-05-22
Reporter: mazda (deferred from add-absolute-volume-set tasks.md 5.4)

## Why this isn't done in `add-absolute-volume-set`

The change ships a linear `level × 10` mapping for `set volume N`. amixer's
`%` scale is dB-linear in practice, so a perceptually-linear UX would need
a curved mapping (e.g. exponent ~1.4). Without lived experience on the
kitchen ReSpeaker XVF3800 → A10 MkII W rig we can't pick the right curve.

Per [[feedback_no_overengineering]], we shipped linear first and deferred
the recurve until we know it's needed.

## What to do once the feature is live

1. Use `set volume N` across `N = 0..10` on the kitchen rig while
   playing real BBC and Spotify content.
2. Notice which levels the family actually uses. Hypotheses to disprove:
   - Useful range bunches into 2-5 because 6+ is uncomfortably loud
     (would indicate top-heavy linear mapping; recurve with an exponent
     between 1.2 and 1.6).
   - Useful range bunches into 7-10 because 1-6 is inaudible from the
     other end of the kitchen (would indicate the floor is too quiet;
     recurve with an exponent below 1.0, or a floor offset).
3. If neither hypothesis holds and people just use the scale naturally,
   close this issue as `wontfix`.

## What would change if we recurve

Single arithmetic change in `crates/radiobox-orchestrator/src/skills/playback_control/volume.rs`
inside `dispatch_volume_set`. No protocol change (still `absolute_percent`),
no voice-surface change, no spec scenario change (scenarios assert the
percent for a given level, but the spec ADDED requirement defines the
mapping rule — that rule and the 4 explicit level→percent scenarios
would need updating together).

## Don'ts

- Don't recurve before observing real usage. The linear default is
  intentional, not an oversight.
- Don't promote to an OpenSpec change until at least a week of family
  use has happened. One person trying it for 10 minutes isn't enough
  signal.

## Related

- OpenSpec change: `openspec/changes/add-absolute-volume-set/` (design.md
  documents the linear mapping decision and explicitly defers recurving).
- [[feedback_no_overengineering]] — ship simplest, recurve on evidence.
- [[project_hardware_respeaker_xvf3800]] — kitchen audio chain.

### 2026-11-22 — spec-trace run 1: the voice and MCP volume paths use different scales

Found while linking `playback` scenarios to tests
(`.scratch/spec-traceability/PARKED.md`, "Volume scale"). Voice "volume N" is
linear, `level * 10`, with ±10 steps
(`crates/radiobox-orchestrator/src/skills/playback_control/volume.rs`), as the
spec says. `POST /mcp/tools/playback_control` uses `28 + 8 * (N - 1)` with ±8
steps (`crates/radiobox-orchestrator/src/http/playback/mod.rs:74`, `:342`),
from commit `d410b231`, which recalibrated only the MCP path for the Apple
USB-C dongle that `2026-06-11-pipewire-airplay-zones` later removed. So a
voice-free check through MCP does not exercise the scale a listener gets, and
whatever this issue decides should be applied to both paths.
