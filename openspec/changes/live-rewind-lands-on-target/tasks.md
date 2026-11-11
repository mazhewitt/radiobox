## 1. Resolver: the rewind lands on its target

- [x] 1.1 Failing tests (`resolver/tests/unit/playback-behaviour/liveShim.test.ts`, rowI): the master→shim rewind spawns with `--start=-<position_s>` and sends no seek IPC; a slow duration report still answers `ok:true rewound_s=<requested>` with the shim positioned; clamped `rewound_s` when the duration is known. Rewrite the old "duration not reported → ok:false, no seek" expectation, which pinned the bug.
- [x] 1.2 `startFromEndSeconds` spawn option → `--start=-N` (`mpvArgs.ts`); `swapMasterToShimAndSeekBody` uses it
- [x] 1.3 Contract case `seek/internal-error` (`resolver/tests/contract`, `npx vitest run tests/contract -u`)

## 2. Orchestrator: a failed seek is not "out of buffer"

- [x] 2.1 Failing tests from the contract fixture: `seek_relative` rewind and `restart` on live with `internal` → `resolver_seek_failed`; `seek_out_of_buffer` still → `rewind_out_of_buffer`; `back_to_live` keeps its phrase
- [x] 2.2 `SeekOutcome::Failed` / `RelativeSeekOutcome::Failed`; map them in `playback_ops`

## 3. Respawned shims and short rewinds (.scratch/archive/live-rewind-position-loss/01, 02)

- [x] 3.1 Failing tests: a stall respawn of a rewound shim (`stall.test.ts`) and a zone switch while rewound, playing and paused (`rowG-zone-reroute-keeps-pause.test.ts`), assert `--start=-<lag>`; rewinds of 30 s / 100 s / 180 s get end zones of 7 / 25 / 45 s (`liveShim.test.ts`)
- [x] 3.2 `liveShimLagS` + `resumeStartOpts` shim branch (`spawnPlayback.ts`); `liveShimEndZoneS` (`liveShim.ts`) in `maybeTriggerLiveShimReopen`
- [x] 3.3 Critic follow-ups: `--start=-0` → at least 1 s (mpv reads -0 as the oldest point, proven on the VM); end-zone floor + 5 s minimum pinned; paused zone-switch lag growth pinned (Date-only fake); shim spawn time + placement stamped with the state replace; spoken-text tests for the rewind and restart failures; `BackToLiveSeekOutcome::OutOfBuffer` → `SeekFailed`; resolver message logged on back_to_live and on-demand restart

## 4. Gate and deploy

- [x] 4.1 `make test-local`, then `make test-all`. The VM leg needs `deploy-vm` first because the resolver image changes. Green on the Studio 2026-11-03 (test-local, deploy-vm, test-all all EXIT=0). Live VM rewinds of 0, 30, 60, 120 and 300 s against real Radio 4 landed on target.
- [x] 4.2 `make update-pi` from a clean workspace — deployed 2026-11-03 from the clean Studio main checkout (701a81d0); update EXIT=0, failed=0, image freshness OK; `make verify-pi` EXIT=0 (ok=82 failed=0)
- [ ] 4.3 Live: "rewind 5 minutes" on Radio 4; check the `master_to_shim_seek` span is `ok:true` and the audio is 5 min back
- [ ] 4.4 Archive (diff `openspec/specs/` after archiving)
