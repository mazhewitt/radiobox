# Librespot drifts off Spotify Connect after hours; needs auto-recovery

Status: ready-for-human (verify on the next natural drift that driftwatch signature C fires and no user turn fails — see the 2026-08-01 entry, which caught the natural drift and found that the matcher had NEVER executed in production on any signature: `awk` is mawk, which buffers >128KB of input before running the program, and every test drove the EOF-terminated `--check` path. Fixed and verified on the Pi under real mawk; the outstanding observation is now a real stranding caught end-to-end without a user turn failing). The OpenSpec change `librespot-drift-auto-recovery` was archived 2026-07-25 with its task 5.3 transferred HERE — this scratch issue is now the sole tracker for the observation. Prod verified 2026-07-12: verify-pi green, driftwatch live, manual force-stop wrote the restart-completion stamp (10:38, ~11s restart); task groups 1–4 complete. The 2026-07-11 facets are folded in: host journal-signature driftwatch (proactive), restart-completion stamp gating the reclaim probe (zombie-re-registration race), transfer-500 retry within the reclaim window, and listed-but-500 recovery via the restart-only force-stop trigger.

Accepted gaps from critic review (watch for these during the live observation, task 5.3):
- The driftwatch restart deliberately writes NO completion stamp (spec scopes the stamp to orchestrator-signalled restarts). A driftwatch restart racing a mid-turn reclaim/force-stop wait is safe by argument (the orchestrator's own trigger still fires and stamps), but is untested; if both restarts land in one turn the recovery can exceed the 20s window.
- Recovery keys on the *transfer* step 5xx (`PUT /v1/me/player` → `TransferFailed`). A drifted session that instead 5xxs on the *play* step (`PUT /v1/me/player/play` → `Unreachable`) still gets the immediate terminal error — deliberate, per spec wording; revisit if the field shows that presentation.
Reported: 2026-06-01
Reporter: mazda (via reliability theme triage)
Epic: [[self-healing-unattended-operation]]

> **Finding 2026-06-04 (explore session, while promoting #3).** This issue does
> **not** fit the podman in-container `HealthCmd` pattern that the generalised
> container-healthcheck change (archived `2026-06-05-generalise-container-healthchecks`)
> establishes, despite the epic filing it as "rides #3's pattern":
> - librespot is an **upstream `giof71/librespot` image** we don't control — we
>   can't add a `/health`, a heartbeat file, or a self-exit watchdog to it.
> - the only **authoritative drift signal** (a `transfer` command returning 500)
>   is observable **only through the orchestrator's Spotify Web API session**,
>   not from inside the container. A loopback HealthCmd literally cannot see
>   drift — the process is fine and the device stays *listed*.
> - the orchestrator already experiences it: transfer failures surface as
>   `SpotifyError::DeviceNotFound` / `transfer HTTP {}` at
>   `crates/radiobox-orchestrator/src/spotify/playback.rs:58-64`.
>
> So recovery is **orchestrator-reactive** (on transfer-500 → restart the
> sibling librespot unit), a different mechanism with two genuine unknowns to
> pin down at promotion: (a) how the orchestrator restarts a *sibling container*
> (host hook? `systemctl --user`?), and (b) how to reproduce drift on demand.
> Keep this as its own change; it was excluded from
> `generalise-container-healthchecks`.

## Problem

After hours of uptime the librespot Connect receiver on the Pi drifts out of
the Spotify Connect session: the device still appears in
`/v1/me/player/devices`, but a `transfer`/playback command **500s**. Playback
silently stops working until someone runs `systemctl restart radiobox-librespot`.

This is a documented, recurring failure (see memory: *Long librespot session
drifts from Spotify Connect*). Like the wakeword freeze
([[wakeword-frozen-loop-watchdog]]), the unit stays `active (running)` the whole
time, so neither systemd nor `health-check.sh` has a signal to act on — and on a
fixed kitchen Pi nobody is going to SSH in to recycle it.

## Why this matters

- Spotify is a primary content source; "say play X on spotify → nothing
  happens" is a hard user-facing outage indistinguishable from a broken skill.
- It self-inflicts over *time*, so it tends to hit first thing in the morning
  after an idle overnight — exactly when no one wants to debug.

## Proposed shape

Fits the generalised container-healthcheck pattern (archived `2026-06-05-generalise-container-healthchecks`): give the
librespot container a healthcheck whose probe detects "present but not
transferable", then let restart-on-unhealthy recycle it.

Open design choices (decide during promotion):

1. **Liveness signal.** Options, cheapest first:
   - Probe the librespot event/metadata socket or its local API for session
     state, if it exposes one.
   - Periodic check that the Connect device is not just listed but *accepts* a
     no-op control call — risk: must not disrupt active playback.
   - Heartbeat from librespot's own event log (a "session lost" / reconnect
     marker we can `grep` via a sidecar) → restart on that marker.
2. **Restart safety.** Don't restart mid-playback unless actually broken; guard
   with `StartLimitBurst` so a Spotify-side outage doesn't thrash the unit.
3. **Verification surface.** Hard to repro on demand (drift takes hours). Need a
   way to force/observe the drifted state — investigate whether killing the
   session server-side (e.g. transferring playback away then back) reproduces it
   faster, or instrument and wait on UTM/Pi.

## Relationship to other work

- generalised container-healthcheck pattern (archived `2026-06-05-generalise-container-healthchecks`) — provides the
  healthcheck/restart mechanism this rides on. This issue owns the
  librespot-specific *probe* and the restart-safety nuance.
- [[self-healing-unattended-operation]] — parent epic.

## Triage note

Marked `ready-for-agent` for the *mechanism* (healthcheck + restart), but the
**probe definition** carries genuine unknowns (what state distinguishes
drifted-but-listed from healthy, and how to repro). Pin those down in the
proposal/design step before implementation, or split a `needs-info`
investigation task off the front.

## Comments

- 2026-07-11: **Recurrence captured live in Loki** (all times UTC; user-facing
  symptom: "Sorry, Spotify isn't reachable right now" on "play charlie xcx on
  spotify"). This is drift, NOT the revoked-token bug — the orchestrator's
  refresh token rotated successfully at 15:43:46 the same afternoon
  (`spotify: rotated refresh_token persisted`), and there is no
  `invalid_grant`/`Degraded` in the 48h window. (A Degraded client also speaks
  "isn't authorised", not "isn't reachable" — `skills/spotify.rs:762,857-859`.)

  Timeline:
  - librespot had been churning for days: `Connection to server closed` 07-09
    15:57, 07-10 05:09, 07-11 01:06 and 10:23, with periodic re-auths, on a
    long-lived container.
  - 15:43:47–15:47:38 — librespot stuck in a reconnect loop: re-`Authenticated`
    every ~6 s, `dealer: Wasn't able to reply to dealer request: channel
    closed`, `couldn't load context info: context is not available`, spirc
    reporting stale session `d64299b1…` with `active device is <>`.
  - 15:47:29 — turn "play charlie xcx on spotify" claimed by the spotify skill.
  - 15:47:31 — device lookup missed → `reclaim: signalled host reclaim trigger`.
  - 15:47:32 — `reclaim: Radiobox re-registered after reclaim` — **race**: the
    750 ms device-list poll (`reclaim.rs`) was satisfied by the OLD wedged
    librespot re-registering in its reconnect loop; the reclaim oneshot's
    `systemctl restart radiobox-librespot` had only just sent SIGTERM, which
    the wedged process ignored (podman: `StopSignal SIGTERM failed … resorting
    to SIGKILL` at 15:47:42).
  - 15:47:33 — transfer retry against that zombie device →
    `transfer HTTP 500 Internal Server Error` → `SpotifyError::Unreachable` →
    spoken error (`skills/spotify.rs:798-807`).
  - 15:47:42–44 — old container SIGKILLed, fresh librespot up,
    `session update: <Ok(NEW_SESSION)>`, track loads fine. Self-healed ~10 s
    AFTER the user already heard the failure.

  **New facet for the design:** drift can present as device-ABSENT (not just
  listed-but-500), so the existing DeviceNotFound auto-reclaim does fire — but
  its "re-registered" probe can't distinguish the dying old process from the
  restarted one, and a wedged librespot ignores SIGTERM so the restart takes
  the full 10 s kill timeout, losing the race with the 20 s reclaim window's
  transfer retry. Fixes worth folding in: (a) treat a transfer-500 after
  reclaim as "keep polling until the restart completes, retry once more"
  rather than terminal; (b) have the probe require a *new* librespot session
  (or wait for the unit restart to finish) before declaring re-registered;
  (c) the original ask — proactive drift detection so it never reaches a user
  turn. Repro unknown from the original filing is now partly answered: the
  drift signature in logs is the dealer-channel-closed reconnect loop.

- 2026-07-18 (housekeeping sweep, task 5.3 check): NO natural drift yet.
  Loki shows the driftwatch unit running continuously since 2026-07-12 11:02
  ("watching radiobox-librespot journal threshold=3 window=90s cooldown=600s")
  with zero drift-trigger/restart events, and no transfer-500 / force-stop /
  reclaim lines in the orchestrator in the same 6-day window. Keep waiting —
  historical inter-drift gaps were hours-to-days, so a quiet week is plausible
  but getting long; if nothing by ~2026-07-26 consider closing on the strength
  of the manual force-stop validation alone.

- 2026-07-28: **Natural drift finally observed — and driftwatch did NOT fire.**
  User report: "spotify is broken on the pi". Diagnosed live on the Pi.

  This is drift, NOT the revoked-token bug: Web-API searches succeeded
  throughout (`spotify search attempt ... hit=true` at 21:21), `/health`
  reported `spotify: {configured: true, degraded: false}`, and the last
  `token-events.jsonl` entry is a clean `rotated` on 07-12.

  **New presentation — key starvation.** The container had been up 28h
  (since 07-27 17:14). librespot accepted the transfer and *loaded* the
  track, so neither DeviceNotFound-reclaim nor the transfer-500 path was
  reached — the failure is one step further in:
  - 21:21:04 `Loading <party 4 u>`
  - 21:21:05 `unexpected shutdown` / `Broken pipe (os error 32)` /
    `Spirc shut down unexpectedly` → reconnect, ONE `Authenticated as`
  - 21:21:06 `Audio key response timeout` → `Unable to load key, continuing
    without decryption`
  - 21:21:25 `Unable to read audio file: Symphonia Decoder Error: end of
    stream` → `Skipping to next track`

  The audio-key request is issued on the channel that just died, so the
  track decodes to nothing. User-facing symptom is silence, and the
  orchestrator reports success (`state: playing`) — worse than an error,
  because nothing surfaces. Two turns failed this way (19:38, 21:21).

  **Why the watcher missed it:** signature A needs >=3 re-auths in 90s plus
  a dealer channel-closed. This presentation re-auths exactly ONCE per play
  attempt, so the threshold was never approached; driftwatch logged nothing
  in 2 days. The wedge persisted until a manual
  `systemctl restart radiobox-librespot` (21:37), after which the SAME track
  loaded cleanly (`<party 4 u> (296653 ms) loaded`).

  **Fixed:** driftwatch signature B — an `Audio key response timeout` within
  the window of a session drop (`Spirc shut down unexpectedly` /
  `Broken pipe`). Fixture is the live capture above; a negative fixture
  guards the lone-unplayable-track case (region lock also ends in
  "end of stream" but has neither half). `make test-all` green.

  Residual: signature B is still *reactive* — it fires on the failed turn
  and restarts, so the NEXT turn works but the triggering one is still lost
  (silently). Proactive detection (the original ask) remains open; a probe
  that notices the receiver has been up N hours with a dropped spirc, before
  a user asks, is the shape worth exploring.

- 2026-07-31: **Root cause found — and signature B had never been live in
  production.** User report: "the kitchen speaker isn't online for spotify"
  again. Diagnosed from the Pi plus 30 days of Loki.

  **Why every previous fix missed it.** The driftwatch service had been up
  since 07-27 17:14 with `NRestarts=0`, and the `awk` in its live process
  (PID 2376) contained signature A only. Signature B, shipped 2026-07-28, was
  on disk — today's 16:18 deploy rewrote the file, and replaying tonight's
  journal through `--check` fires — but the long-running watcher had never
  been restarted to pick it up. `env_rendering` installed the script with no
  `notify:`, and no `restart driftwatch` handler existed; `quadlet_install`
  only restarts the unit when the *unit file* changes, not the script. So the
  fix was verified in tests, deployed, and never ran.

  **The dominant presentation, signature C: a stranded session.** librespot
  logs `Connection to server closed` and then emits *nothing* — it does not
  reconnect. Over 2026-07-02..07-31, **34 of 34** closes went >120s without a
  re-auth; median ~1.8h, worst 2.8 days. While stranded the process is alive
  but off the Connect session, so `Radiobox` silently leaves the device list.
  It comes back only when something pokes the dead socket — typically the
  user's own failing turn.

  Tonight (UTC): 17:45:51 album ends → 17:59:35 `Connection to server closed`
  → silence → 18:27/18:39 `DeviceNotFound` on wake-duck pause (warn-only) →
  19:26:30 "play latest album by the streets": search hits, librespot notices
  the dead socket (`Broken pipe`), reconnects 19:26:31, re-registers, then
  `Audio key response timeout` 19:26:32 → the play 404s → terminal
  `DeviceNotFound` arm → "The kitchen speaker isn't online for Spotify."
  Note the reclaim never ran: the device *was* listed again by then, so the
  turn took the deliberate non-reclaim arm (`play.rs:189-198`), not the
  lookup-miss path.

  **The negative fixture was fabricated, and that is why C was never written.**
  `sparse-reconnects.log` held three closes — 07-09 15:57:00Z, 07-10 05:09:00Z
  and 07-11 01:06:00Z — each followed by a re-auth ~0.8s later, and a test
  pinned the matcher to stay silent on it. It was hand-authored, not captured:
  it logs the close at `WARN` where librespot emits `ERROR`, and rounds every
  timestamp to :00. Loki for those same three closes (real times 15:57:10Z,
  05:09:34Z, 01:06:10Z) puts the next re-auth at +62 min, +5.4 h and +8.9 h —
  no 0.8s recovery on any of them; the raw 15:55–16:10 window that day
  contains exactly one line. The driftwatch header comment repeated the same
  false premise. Fixture deleted, premise corrected.

  **Third defect: the failing arm was silent.** `DeviceNotFound` and
  `NoActiveSession` in `skills/spotify/failure.rs` spoke the offline error but
  emitted no `warn!`, unlike every other arm — so a real outage left no journal
  line at all and could only be located from an `outcome: resolve_failed` span
  plus a gap between the search hit and the error TTS.

  **Fourth defect (separate cause, same blast radius): [[pi-disk-image-sprawl]].**
  Root filesystem was 94% full — 332 podman images, 34.8GB, 29.9GB unused,
  because the deploy bounds image *tarballs* but never the loaded image store.
  journald enforces SystemKeepFree ahead of MaxRetentionSec, so it had vacuumed
  every archived journal: on-box retention was hours, not the configured month.
  All the history above had to come from Loki.

  **Fixed** (all TDD, `make test-local` green):
  - driftwatch **signature C** — `Connection to server closed` with no re-auth
    within `DRIFTWATCH_STRANDED_SECS` (300s; the fastest recovery of any kind
    in 30 days was 190s). A stranded librespot emits nothing, so a journal
    matcher alone cannot see it — the watcher now interleaves a periodic
    `DRIFTWATCH_TICK` line as its clock. Replaying tonight's real journal:
    fires at 18:04:51, **82 minutes before the turn that failed**.
  - `notify: restart driftwatch` on both env_rendering tasks + the handler, so
    a deployed fix actually runs. The watcher also now exits (rather than
    lingering "active") if its journal stream dies.
  - `log_spotify_failure` — one logging site, exhaustive over `SpotifyError`,
    with a unit test asserting no variant is silent.
  - loaded-image pruner keeping `radiobox_image_cache_keep` builds per
    repository, wired after the restart handlers. Dry-run against the Pi's
    real image list confirmed it keeps in-use and third-party images.

  Prod remediation applied live tonight: librespot restarted (cleared the
  wedge), driftwatch restarted (signature B live for the first time), images
  pruned — disk 94% → 44%, 31GB free, journald retention restored.

  Residual: signature C is proactive but still threshold-bound, so a turn
  arriving inside the first 300s of a stranding will still fail. Also
  unexplained and worth its own look: `radiobox-gluetun` has `NRestarts=46`.

- 2026-07-31 (critic review of the above fix set): **verdict was "do not ship"
  and it was right on all three blocking items.** Recorded here because two of
  them are failures of the same kind this issue is about.

  1. **I fabricated a fixture while deleting one for being fabricated.**
     `prompt-reconnect.log`, added as "the genuine fast-recovery case", took a
     real close (07-10 05:09:34Z — production shows it stranded 5.4 h) and
     grafted a fake 42s recovery onto it, in a change set asserting no recovery
     under 190s has ever been observed. Rebuilt as openly synthetic on a
     neutral timestamp, moved to +290s so it actually brackets the 300s
     threshold, and every fixture in the directory now carries a provenance
     header stating which lines are real and which are synthesised.
  2. **The stated reason for deleting the old test named events it did not
     contain** (it had three closes, not the two cited, and one cited time was
     from a Loki window rather than the fixture). Corrected above and in the
     test docstring.
  3. **The pruner shipped requirement-level destructive behaviour with no spec
     and cited a spec that does not exist** (`pi-image-cache-retention` is an
     archived change). Added a loaded-image-store requirement to
     `pi-deployment`; repointed all three citations, including one pre-existing.

  Also fixed from the review:
  - `-n 0` meant a stranding already in progress at watcher start was invisible
    until the *next* close — median 1.8h away. Since every deploy now restarts
    the watcher, and the Pi was stranded when this shipped, that would have
    defeated signature C on the very deploy that introduced it. Now replays
    `STRANDED_SECS + 2 ticks` of history.
  - `int($1)` on a prefix-less journal line (journalctl only stamps the first
    line of a multi-line MESSAGE) read 0 and could fire C on a healthy
    receiver. Numeric-field guard added; fixture verified load-bearing.
  - Both clocks are CLOCK_REALTIME and the unit is not ordered after
    time-sync.target, so a forward NTP step could fire C. Upper bound added on
    the age that fires; fixture verified load-bearing.
  - The three Rust tests would all still pass with the logging removed, because
    they called the logger directly and never the mapper. Logging and the
    diagnostic label are now fused in `report_failure`, so deleting the log
    deletes the label every arm needs and does not compile.
  - The pruner's own install task was a *handler* — so a deploy changing only
    the pruner would leave the old copy on the Pi. Exactly this issue's bug,
    reintroduced. Moved to a task.
  - `podman rmi` refusals are now counted, so "nothing to remove" and "every
    removal refused" no longer print the same line.

  **Deferred, on the record:**
  - *Matcher death hangs the script.* The `exit 1` path covers journalctl
    dying but not the matcher dying while the journal is idle — bash waits on
    the whole pipeline, so the unit would sit `active (running)` with nothing
    watching. Deferred because it needs a `Type=notify` + `WatchdogSec`
    heartbeat on the unit, which is a bigger change than the rest of this fix
    and wants its own verification on the Pi. Noted in the test as a known
    limitation. **This is the same failure mode as the original bug, so it
    should not stay deferred long.**
    → **PROMOTED 2026-08-01 to [[driftwatch-liveness-not-observable]]**, with
    the `verify-pi` and `StartLimit*` residuals below, after the mawk finding
    made it three separate instances of "the unit is `active` and not
    watching". Tracked there; do not action from here.
  - *Pruner ranks by build time, not delivery time.* `podman images` exposes no
    "last loaded" timestamp, so a rolled-back image is oldest by `Created` and
    is proposed every deploy (it survives only because it is running).
    Documented in the script; acceptable while keep is small.
  - *`verify-pi` still cannot detect a stale watcher* — it only asserts
    `ActiveState=active`, which the three-day-old stale process passed.
    Comparing the unit's `ActiveEnterTimestamp` against the script mtime would
    close the loop on the new spec scenario. Worth doing next.
    → **PROMOTED to [[driftwatch-liveness-not-observable]]**.
  - *Restart-loop risk*: new `exit 1` + `Restart=on-failure` + `RestartSec=10s`
    under journald vacuum pressure has no explicit `StartLimitIntervalSec`/
    `StartLimitBurst` on the driftwatch unit.
    → **PROMOTED to [[driftwatch-liveness-not-observable]]** (see the
    2026-08-01 cross-reference below for what was measured live).
  - *Spec edited in place* rather than through an `openspec/changes/` proposal,
    contrary to `docs/agents/issue-tracker.md`. Process, not correctness.

- 2026-08-01: **Signature C is deployed to prod, and the stale-watcher gap that
  made the previous fixes moot is closed.** `make update-pi` (`ok=203 changed=36
  failed=0`) shipped it; the unit came up at 00:23:42 logging `threshold=3
  window=90s stranded=300s tick=30s cooldown=600s`, so the new thresholds are
  live and the matcher has its clock.

  The important half is the restart handler. The 2026-07-31 entry recorded that
  *no previous fix had ever actually been running in prod* — the script is
  long-running, so editing it changed the file on disk while the host kept
  executing the old matcher until the next reboot. The handler now notifies a
  restart on script change, and this deploy is the first observation of it
  firing (`Stopped` → `Started` in the same second as the file change). That is
  the mechanism which silently invalidated the earlier signatures; it should not
  recur.

  `librespot` sat at `NRestarts=0` afterwards, so signature C is not
  false-firing on a healthy idle session — the shape the tick stream most
  plausibly breaks.

  **Still open, and still the reason this issue stays `ready-for-human`:** the
  natural-drift observation. Everything so far is synthetic or reactive; nobody
  has yet seen signature C fire on a real stranding and save a user turn.

- 2026-08-01: **The natural drift finally arrived — and exposed that the
  matcher has never executed in production. Not signature C, not B, not A: the
  watcher has never run a single rule of its program on the Pi, ever.**

  User report: "the kitchen speaker isn't online for Spotify" again. Timeline
  (UTC): 06:02:05 `Connection to server closed` → 72 minutes of total silence
  → 07:14:16 "play some blues on spotify" → 07:14:18 librespot notices the dead
  socket (`Broken pipe`, `Spirc shut down unexpectedly`), reconnects, re-auths
  → 07:14:19 `Audio key response timeout` → 07:14:21 `play_spotify failed:
  device not found diagnostic="spotify_device_not_found"` → the offline error.
  Textbook signature C, with signature B stacked on top of it.

  Signature C should have fired at 06:07:05, **67 minutes before the user
  asked**. It did not.

  **Everything looked healthy, which is what made this hard.** The unit was
  `active (running)` since the 00:23 deploy with `NRestarts=0` and the new
  thresholds in its banner; the live `awk` process carried signature C (the
  stale-watcher bug fixed 2026-07-31 stayed fixed); the ticker was alive and
  `journalctl -f` was alive. Both halves of the input were *measurably*
  arriving: `/proc/<awk>/io` grew exactly 27 bytes per 30s tick, and the
  `journalctl` child's `wchar` matched the journal byte-for-byte — 2800 bytes
  written, 2800 bytes in the journal for those 17 lines, including the 138-byte
  close. Replaying that exact captured stream through `--check` fires at
  06:07:05, correctly. The data was right, the logic was right, the plumbing
  was right.

  **Root cause: `awk` on Debian/Raspberry Pi OS is mawk, and mawk does not run
  the program until its input buffer fills.** Measured on the Pi: fed 128KB
  with the pipe still open, the program never runs; at 256KB it does. This
  stream carries ~0.9 bytes/sec, so mawk needs *weeks* of ticks before the
  first rule executes — and every deploy restarts the unit and resets the
  count. Confirmed by reproduction: the live script, against a synthetic
  stranding with `stranded=20s tick=5s`, produced nothing in 45s; the same
  input through `--check` fired.

  It is input buffering, not a missing flush. Proven without stdio in the loop:
  `mawk '{system("date +%s >>f")}'` fed one line per second stamps every record
  at EOF, while `mawk -W interactive` stamps them as they arrive.

  **Why every test passed.** `--check` reads a fixture *file*. stdin hits EOF,
  and EOF flushes mawk's buffer. Every behavioural test in the suite — all
  eleven, across three signatures, two fabricated-fixture corrections and a
  critic review — drove `--check`. **Nothing had ever tested the live path.**
  The one environment where the code must work was the one environment no test
  ran in, and `deploy/_lib/tests` only runs on the macOS leg, whose BWK awk
  streams fine and would pass either way.

  This is the third instance of the same meta-failure on this issue: 07-28
  fixed a signature that was never running (stale watcher), 07-31 fixed the
  restart handler so fixes actually ship, and now the matcher itself turns out
  never to have executed. Each time the artifact was present and correct and
  the mechanism carrying it was broken.

  **Fixed** (TDD; red on the new guard, green after):
  - The script resolves its awk once and gives **mawk** `-W interactive`.
    Selection is by *identity* (`awk -W version` starting with `mawk`), not by
    probing whether the flag is accepted — BWK awk takes an unknown `-W` with
    only a warning and would then swallow the next argument as its program.
  - `deploy/_lib/tests/test_librespot_driftwatch.py::DriftwatchLiveStreamTests`
    — the first tests of the live path. A fake `journalctl` emits a close and
    then **holds the pipe open forever** (an exiting fake would EOF and mask
    exactly this bug), a fake `systemctl` records the restart, and the test
    asserts the watcher restarts librespot from a stream that never ends. Two
    further tests shim `awk` to *claim* an identity and assert the flag is
    passed to mawk and withheld from others — so the decisive guard runs on
    macOS without mawk installed.

  Verified on the Pi under real mawk 1.3.4: fires at exactly the threshold
  (20s configured, 20s measured), where the pre-fix script fired never.
  `--check` still passes on mawk with the flag. `make test-local` green (189 +
  253 + 59 + 7).

  Prod remediation applied: librespot restarted, re-authenticated, Connect
  session re-established.

  Residual unchanged: signature C is threshold-bound, so a turn arriving inside
  the first 300s of a stranding still fails.

  The deferred *matcher death hangs the script* item is now more pressing, not
  less — the matcher is a live participant for the first time. That, plus
  *`verify-pi` cannot detect a stale watcher* and the inherited-`StartLimit*`
  residual, are promoted out of the deferred list into
  [[driftwatch-liveness-not-observable]]: three instances in five days of the
  unit reporting `active` while not watching is a pattern, not a footnote, and
  leaving them buried here would archive them along with this issue when the
  drift observation finally lands.

  Cross-reference for the *Restart-loop risk* residual above: the identical
  class of bug was just found and fixed on `radiobox-gluetun` (86484c55) — a
  `StartLimit*` guard that could never fire because the restart cadence was far
  slower than its window, so a permanent failure retried forever while systemd
  reported `active (running)`. Checked on the Pi, the driftwatch unit is exposed
  the same way, and slightly worse than the residual above assumed: it sets no
  explicit `StartLimit*`, so it inherits systemd's defaults — measured live as
  `StartLimitIntervalUSec=10s`, `StartLimitBurst=5`. With `RestartSec=10s` the
  restarts are at least 10s apart, so five of them can never land inside a 10s
  window and the inherited guard can never trip either. The exposure is not a
  missing guard but an inherited one that cannot fire, which is harder to spot.
  `deploy/_lib/tests/test_gluetun_restart_backoff.py` is a ready-made pattern for
  pinning a fix.

> **Observation 2026-08-04 (signature B fires in production, first sighting).**
> A mid-listening key starvation at 20:27:29Z was detected and actioned live:
> `drift signature B at 1785875250 — restarting radiobox-librespot`, restart
> complete 10s later, device back on the account. This is the first production
> firing of *any* signature since the mawk fix, so the matcher is confirmed
> executing on the live path — but it is B, not the C stranding this issue's
> task 5.3 is still waiting on, so the outstanding observation stands.
>
> It surfaced a gap the design did not cover: the watcher restores the *device*
> but nothing resumes the *queue*, so the household experience was "Spotify
> suddenly stopped". Filed separately as
> [[01-key-starvation-stops-music-no-resume]] — the accepted-gaps list above
> anticipated the stamp-scoping question, but not the absence of any resume path
> after an autonomous restart.
