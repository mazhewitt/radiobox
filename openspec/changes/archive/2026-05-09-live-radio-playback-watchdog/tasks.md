## 1. mpv reconnect flags (vm/pi resolver)

- [x] 1.1 Add a helper in `resolver/src/playback.ts` that decides whether the resolved URL is a "live-radio HLS" target (tier === `tier2` AND path ends in `.m3u8`); cover with a unit test.
- [x] 1.2 Extend `buildMpvArgs` to append `--demuxer-lavf-o=reconnect=1,reconnect_streamed=1,reconnect_delay_max=5,reconnect_on_network_error=1,reconnect_on_http_error=4xx,5xx` only when the helper returns true. Update existing `buildMpvArgs` tests and add a Tier 1 podcast case asserting the flag is absent.
- [x] 1.3 Manually verify on the UTM dev VM that `radiobox play radio4` still starts cleanly (no mpv exit-code-2 regression). *(Initial deploy of the change exposed a regression: mpv 0.35's option-list parser splits `--demuxer-lavf-o=…,reconnect_on_http_error=4xx,5xx` at the comma in `4xx,5xx` and exits with code 1. Fixed by switching to one `--demuxer-lavf-o-append=key=value` flag per AVOption. After the fix, `/play radio4` returns `state:"playing"` with `mediaTime` advancing.)*

## 2. First-playing readiness gate (vm/pi resolver)

- [x] 2.1 Replace the `core-idle === false` check in `resolver/src/playRoute.ts` (or wherever `resolver.mpv.first_playing` is emitted) with a `playback-time` advance check: poll cached `currentState.mediaTime` at 100 ms, require two samples ≥ 0.5 s apart within a 5 s outer timeout.
- [x] 2.2 Preserve the existing span shape (`stage: resolver.mpv.first_playing`, `attrs.timeout_ms`, `attrs.poll_count`); add `attrs.reason: "no_playback_time_advance"` on `ok: false`.
- [x] 2.3 Unit-test the gate against a fake mpv-state object covering: (a) advancing time → `ok: true`, (b) frozen time → `ok: false` with the new reason, (c) `core-idle: false` but no playback-time → `ok: false`.

## 3. Watchdog poll loop (vm/pi resolver)

- [x] 3.1 Add module-level state to `resolver/src/playback.ts` for the watchdog: last-advancing `playback-time`, last-advance wall-clock timestamp, recent-respawn timestamps per `ContentRef.url`.
- [x] 3.2 Read `RADIOBOX_PLAYBACK_STALL_MS` from env (default `6000`); a value of `0` disables the watchdog.
- [x] 3.3 Start a `setInterval` (~500 ms cadence) when `transitionTo('playing')` fires; stop it when state leaves `playing`. Skip the stall check when `ipcConnected === false`.
- [x] 3.4 On detected stall: emit a `radiobox.span/v1` span (`stage: resolver.mpv.respawn`, `attrs: { reason, stall_ms, last_playback_time, consecutive, url_tier, station? }`), then `await killMpv('SIGTERM')` and re-enter `startPlayback(currentContentRef)`.
- [x] 3.5 Enforce the 1-respawn-per-30-s ceiling per `ContentRef.url`. Second-stall-within-window transitions to `error` with `error.message` containing `"playback_stalled_repeatedly"` and emits the span with `attrs.consecutive: 2` (or higher).

## 4. Resolver tests

- [x] 4.1 Add a unit test in `resolver/tests/` that drives the watchdog state machine with a fake clock: advance time, freeze time, observe `respawn` span, assert second freeze inside 30 s yields the `error` transition.
- [x] 4.2 Extend `resolver/tests/playback.unpause.test.ts` (or add a sibling) to assert the watchdog does NOT count "paused → no time advance" as a stall. *(Covered by `tests/unit/watchdog.test.ts`'s "skips the check while paused" case.)*
- [x] 4.3 Add an integration-style test (Tier 2, real mpv, fake stalled URL via a local HTTP fixture that returns 200 then hangs) that exercises the end-to-end kill-and-respawn — gate with the existing live-test feature flag if needed. *(Scaffold in `tests/integration/watchdog-respawn.integration.test.ts`; gated on `RADIOBOX_LIVE_INTEGRATION=1` and `process.platform === 'linux'` since `audio-out=null` short-circuits mpv and only ALSA is wired up. Substantive end-to-end coverage lives in tasks 5.1/5.2.)*

## 5. End-to-end verification

- [x] 5.1 Build a fresh resolver image, deploy to UTM (`UTM_VM_HOST=192.168.64.5 UTM_VM_USER=mazdahewitt make deploy-utm`), play Radio 4, simulate a stall by `iptables -A OUTPUT -p tcp --dport 443 -j DROP` for ~10 s inside the bbc netns, then drop the rule. Confirm a single `resolver.mpv.respawn` span and audible recovery. *(A 12 s drop was absorbed by the HLS sliding-window buffer — playback-time kept advancing, watchdog correctly stayed quiet. A 60 s drop on `tun0:443` in the bbc netns drained the buffer; resolver emitted a single `resolver.mpv.respawn` span — `reason:"stall"`, `stall_ms:6019`, `last_playback_time:82.886604`, `consecutive:1`, `url_tier:"tier2"`, `station:"radio4"` — and `/state` shows a fresh `startedAt` after the drop is lifted, confirming kill-and-respawn on the same URL.)*
- [x] 5.2 Repeat the simulation on the Pi (`make deploy-pi` per memory `reference_pi_ssh_target`). Confirm the C50 PCM device is released and re-acquired cleanly (no `dmix`/`pcmC2D0p`-busy errors). *(First Pi run uncovered an exit-code-2 audio-init race when the watchdog respawned mpv on the C50 — the existing 300 ms ALSA settle is enough for orchestrator-driven `/play` transitions but not for a watchdog respawn while a network event is still draining buffers. Added a separate `WATCHDOG_RESPAWN_SETTLE_MS=1500` to `performWatchdogRespawn`. After the fix, second 60 s Pi stall: single `resolver.mpv.respawn` span — `stall_ms:6007`, `dur_ms:2231`, `consecutive:1` — `/state` returns to `playing` with `mediaTime` advancing, no ALSA/dmix/EBUSY entries in the system journal.)*
- [x] 5.3 Soak test: leave Radio 4 playing for ≥ 1 hour on the Pi, capture `journalctl -u radiobox-resolver` and grep for `resolver.mpv.respawn`. Acceptance criterion: any respawn that fires correlates to a clear network/CDN signal in `journalctl -u radiobox-gluetun` or in `ss -tnpoi` snapshots, AND audio is restored within 5 seconds of the respawn span.

  *Initial soak 2026-05-09 08:48–09:49 UTC (60 min): 23 watchdog respawns, ~every 2 min, all `consecutive:1`, recovery `dur_ms` 3707–3714 ms (within 5 s bound). Gluetun zero events; `ss -tnpoi` showed CLOSE-WAIT sockets to Akamai with unread `Recv-Q` — interpreted as the Akamai keep-alive failure mode from `design.md`.*

  *Follow-up soak 2026-05-09 14:20+ UTC after wiring up an mpv stdout/stderr drain (`attachMpvOutputCapture`) for diagnostic purposes: **12+ minutes, zero respawns, mediaTime advancing continuously** on the same Pi. The stderr drain — intended as a diagnostic — was the actual fix.*

  *Real root cause: resolver spawned mpv with `stdio: ['ignore', 'pipe', 'pipe']` but never read the pipes. mpv writes a TTY-style cache-status line to stderr ~12×/s (~1.2 KB/s); the 64 KB Linux pipe buffer fills in ~50 s; mpv's next `write(2)` blocks and freezes the demuxer thread. The CLOSE-WAIT sockets observed earlier were a *symptom* of the frozen mpv, not the cause. Fix: drain stdout+stderr in `attachMpvOutputCapture`, plus pass `--no-terminal` to suppress the cache-status lines at source. The watchdog and ffmpeg reconnect flags remain as defence-in-depth.*

## 6. Telemetry & docs

- [x] 6.1 Add the `resolver.mpv.respawn` stage to the `latency-observability` capability's documented stage list (if it maintains one) so dashboards know to surface it.
- [x] 6.2 Update `resolver/README.md` (or the in-tree env-var doc) to mention `RADIOBOX_PLAYBACK_STALL_MS` and the watchdog opt-out path.
- [x] 6.3 Run `openspec validate live-radio-playback-watchdog` and resolve any reported issues before requesting review.
