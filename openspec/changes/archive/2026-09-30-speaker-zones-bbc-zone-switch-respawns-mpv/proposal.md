## Why

The main `speaker-zones` spec says a zone switch moves BBC content "WITHOUT restarting the player" and that the player "SHALL NOT be killed". That has not been true since 2026-06-09: WirePlumber does not relocate a running mpv's stream, so the resolver kills mpv and respawns it on the new zone's sink (`resolver/src/spawnPlayback.ts` `reroutePlaybackBody`; the concrete-adapter note in `resolver/src/zone.ts`). Spotify is still moved without restarting librespot.

Found by the step-1 characterisation critic on 2026-09-30 (`.scratch/architecture-debt-survey/07`, "step 1 landed"); `resolver/tests/unit/playback-behaviour/zone.test.ts` pins the kill+respawn. Maz, 2026-09-30: fix the spec to the code.

## What Changes

- `speaker-zones` MODIFIED "Voice command selects the active content zone with live re-routing": only the mpv clauses change. BBC content is moved by killing mpv and respawning it on the target sink; on-demand resumes at its position rounded down to the whole second, live radio rejoins the live edge. The librespot no-restart clause and every scenario name are unchanged; one ADDED scenario covers the on-demand position.
- Spec-only. No code change: the code already does this.

## Impact

- Affected specs: `speaker-zones` (one requirement, copied in full from `openspec/specs/` as of 2026-09-30).
- Split out of `resolver-playback-pause-and-respawn-fixes`, where it was first recorded, so the spec is fixed now rather than after that change's Pi soak. That change keeps its own ADDED `speaker-zones` requirement ("A zone reroute keeps a paused stream paused").
