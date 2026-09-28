## 1. Implementation

- [x] 1.1 Failing `evaluateWatchdogTick` tests: second stall within 30 s respawns (not error); 5/10/20/30/30 s spacing with `consecutive` incrementing; `backoff` while waiting; no-playback-time for 10 s is a stall (fresh and post-respawn, carrying the stalled position); advance and content change end the episode; error with `attempts` at the 10 min ceiling
- [x] 1.2 Failing tests: fresh `/play` and stop reset the respawn ledger; a pause + unpause keeps it
- [x] 1.4 Failing tests: during an open episode an mpv exit, idle/EOF end, spawn timeout or failed respawn books a backoff respawn (no-episode behaviour unchanged); ceiling ends in `playback_stalled_repeatedly`; stop / fresh `/play` cancel a booked respawn; a booked respawn that fires after the episode ended does nothing; the no-playback-time stall falls back to the spawn `--start`
- [x] 1.5 Route those terminal outcomes through `handleTerminalDuringEpisode`; booked respawns go through `performWatchdogRespawn` / `playbackSerial`
- [x] 1.3 Replace the per-URL 30 s rate limiter with a stall episode (backoff, no-playback-time bound, ceiling) in `watchdog.ts`; `attempts` on the give-up span; ledger reset in `startPlayback` / `pausePlayback` / `stopPlayback`

## 2. Verification

- [x] 2.1 `make test-local` — covered by the 2026-09-27 gates (`make test-local` per seam, then `make deploy-vm && make test-all` EXIT=0) on a tree containing this change
- [x] 2.2 Observed on the Pi 2026-09-28 15:45–15:47 during the XVF3800 USB re-enumeration storm (audio-device loss, not a Wi-Fi blip — the mechanism is the same): five `resolver.mpv.respawn` spans, all `ok:true`, `consecutive` 1→2 (stall→exited), 1, 1→2, reasons 4× `stall` / 1× `exited`, `stall_ms` ≈6000; zero fresh-start respawns (`consecutive` 1 shortly after `/play`) across four days of plays. A Wi-Fi-caused curve is still to be seen — tracked in `.scratch/bbc-live-stall-recovery/README.md`. Original: Deploy to the Pi and confirm a Wi-Fi blip produces a `resolver.mpv.respawn` curve with rising `consecutive` in Loki; check the `attrs.reason` distribution of `resolver.mpv.respawn` spans on fresh starts (consecutive 1 shortly after `/play`) to see how often the 10 s no-playback-time bound pre-empts a slow but healthy start
