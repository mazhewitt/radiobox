## 1. Orchestrator: a paused live station resumes in place

- [x] 1.1 Failing tests (`playback_ops/resume_tests.rs`, from the contract fixtures): paused → `/unpause`, no `/play`; stopped/idle → `/play`, no `/unpause`; unpause answering `loading`/`idle`/`error` → `/play`. Replaces `live_resume_rejoins_live_edge_never_unpauses`, which pinned the reported behaviour.
- [x] 1.2 `resume_bbc` live arm: `unpause_paused_live`, fresh `/play` otherwise
- [x] 1.3 Critic follow-ups: "resume the BBC" after Spotify took over rejoins live (`bbc_is_current`); `/state` or `/unpause` failing → `/play`; an unpause still answering `paused` is a resume; bare-path test (`resume_mcp_tests.rs`)

## 2. Resolver: back to live works from behind live on the master

- [x] 2.1 Failing tests (`tests/unit/playback-behaviour/behind-live-after-pause.test.ts`): 60 s pause then `live_edge` respawns the master (`swapped: true`); a second one is a no-op; pauses add up; a WW session stays on WW; still paused → replaced paused; a 5 s pause and a fresh `/play` are not behind
- [x] 2.2 `behindLiveS` / `resetBehindLive` (`pauseResume.ts`, reset in `spawnContent`); `seekLiveEdgeBody` + `shimToMasterInlineBody` respawn the master it is on
- [x] 2.3 Critic follow-ups: a paused respawn counts from its spawn (mutation-checked); reset in null-audio mode too; the failure message names the master respawn, not a shim swap

## 3. Gate and deploy

- [x] 3.1 Gate on the Studio 2026-11-10: every `test-local` leg green except 8 `deploy/_lib` `test_prune_images` cases, which cannot run until the Xcode licence is accepted on this Mac (`/usr/bin/python3` refuses to start; unrelated to the change). `make deploy-vm` EXIT=0 (HEALTHY), `make test-vm` EXIT=0. `make test-all` as one command still owed once the licence is accepted.
- [x] 3.2 Live on the VM against real Radio 4 (2026-11-10, `/say`): pause at `mediaTime` 15.98, 70 s paused (buffer 32 → 102 s), "resume" → same mpv (`startedAt` unchanged), `mediaTime` 19.2 → 29.2 → 49.2, ~85 s behind the buffer end; "back to live" → `swapped: true`, new mpv ~15 s behind the buffer end; "stop" then "resume" → new mpv at the live edge
- [x] 3.3 `make update-pi` from a clean workspace — deployed 2026-11-10 20:34Z from `main` at `335e47d` (Maz); orchestrator and resolver images `335e47d`, healthy, no errors in Loki in the first 80 min. `make verify-pi` red on one check only (span pipeline: no voice turn since 19:04 CET), every other check passed
- [ ] 3.4 Live on the Pi: "pause", wait a minute, "resume" → picks up where it stopped; "back to live" → current audio
- [ ] 3.5 Archive (diff `openspec/specs/` after archiving)
