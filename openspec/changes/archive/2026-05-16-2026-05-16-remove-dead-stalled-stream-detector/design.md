## D1. Why delete the 30-second timer rather than fix it

The 30-second timer is one line away from being a working second stall detector: adding `lastPlaybackTime = value` to the `else` branch in `handlePlaybackTimeChange` (between the existing `lastPlaybackTimeUpdate = now` and the closing brace) would make `timeDelta = value - lastPlaybackTime` actually measure recent inactivity instead of total elapsed playback. Why not do that?

Because we already have a watchdog that does this correctly, with rate-limiting and respawn. Fixing the 30-second timer would reinstate exactly the smell that motivated this change in the first place — two stall detectors with different policies (kill-respawn vs kill-and-error) running on the same signal. The watchdog's choice (one respawn, then `error` on a second stall within 30 s) is the policy the system already documents under `playback` spec scenarios "Stalled live stream is recovered…" and "Repeated stalls within 30 seconds surface as error instead of looping" — and that policy is the one `live-radio`'s "Live-radio playback recovers from mid-stream stalls without user intervention" requirement also assumes ("brief audible gap covering the kill-and-respawn time").

Delete is the lower-friction, lower-future-cost path.

## D2. Why the `content-resolution-service` spec lost a clause but the `playback` and `live-radio` specs did not

The `playback` capability's watchdog requirement already matches runtime. The `live-radio` capability's stall requirement already defers to `playback`. Only `content-resolution-service` carries a stale clause about a kill-and-error 30-second timer. So the delta is one-sided: narrow `content-resolution-service`, leave the other two alone.

The 15-second spawn-to-playing timeout from the same `content-resolution-service` requirement stays — it's a different mechanism (`spawnTimeoutTimer` in `startPlaybackBody`), it works, and removing it would be out of scope.

## D3. Why no playback-spec scenario is added asserting "watchdog is the sole stall path"

Tempting, but a spec scenario of the form "no other path exists" is awkward to express in Given/When/Then and brittle to evolve. The same intent is locked in by Task 2.1's regression test, which asserts the error message contract (`playback_stalled_repeatedly`, never bare `playback_stalled`). If a future change reintroduces a parallel stall detector with a different error string, that test fails. Locking the intent in code where it is enforceable beats locking it in a negative spec scenario.

## D4. Why no behaviour change is visible to clients

The deleted branch is structurally unreachable for normal streams. Any caller that has ever observed `error.message: "Stream stalled — no playback-time progress for 30s"` in production would be evidence to the contrary; the journal record from UTM and Pi shows only `playback_stalled_repeatedly` and `playback_failed_to_start` for stall-class errors. Removing the dead branch therefore changes no observable behaviour. The change is a code/spec consistency fix.
